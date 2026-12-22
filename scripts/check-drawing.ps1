# The smoke check of the drawing tools, in the running app, about ten steps on
# the main path: a rectangle dragged out with its one-key tool keeps the tool
# and stays picked; the settings panel changes it; an arrow dropped on the
# shape and on a box stays attached when the shape moves; a duplicate, a group,
# a delete, and undo each do what they say; a restart finds everything as it
# was; the note exports its shapes as a drawing image; and on a note page a
# shape stays with its text as paragraphs go in above it.
#   pwsh -File scripts/check-drawing.ps1
# It sends no input through Windows and never takes the foreground. Every
# launch passes --no-activate and --no-companion, drives the editor with
# --replay, and reads what was saved with the dump example.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-drawing'),
    # The toolbar style to run in, dock or ribbon (--toolbar); the setting by default.
    [ValidateSet('', 'dock', 'ribbon')][string]$Toolbar = ''
)
$styleArgs = if ($Toolbar) { @('--toolbar', $Toolbar) } else { @() }

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$invariant = [Globalization.CultureInfo]::InvariantCulture
$utf8 = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = $utf8

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}
function Num([string]$s) { [double]::Parse($s, $invariant) }

function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 140) {
    $t = 500
    $timed = foreach ($s in $steps) { $s.at = $t; $t += $gap; $s }
    $timed = @($timed) + @{ at = $t + 700; quit = $true }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
    $path
}

function Invoke-Flumen([string]$folder, [string]$name, [object[]]$steps) {
    $replay = Save-Replay $name $steps
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in $styleArgs) { $psi.ArgumentList.Add($a) }
    # The notes bar starts folded. These replays click its rows, so
    # each launch starts as someone who left it open, keeping the saved tabs.
    $barFile = Join-Path $folder 'tabs.json'
    & { New-Item -ItemType Directory -Force $folder | Out-Null
        $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
        $saved['notes_bar'] = $true
        [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
    foreach ($a in @('--no-companion', '--data-dir', $folder, '--no-activate', '--replay', $replay, '--report-canvas')) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $out = $p.StandardOutput.ReadToEndAsync()
    $err = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(90000)) { throw "flumen did not quit after $name" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($err.Result.Trim()) { throw "flumen complained in ${name}: $($err.Result)" }
    @($out.Result -split "`r?`n" | Where-Object { $_ })
}

function Get-Dump([string]$folder) {
    $dump = & "$examples\dump.exe" $folder 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $folder" }
    @($dump)
}
function Shapes([string[]]$dump) { , @($dump | Where-Object { $_ -like 'shape *' }) }
function Lines([string[]]$dump) { , @($dump | Where-Object { $_ -like 'line *' }) }

function Key([string]$key) { @{ key = $key } }
function Click([string]$probe) { @{ click = $probe } }
function Pause([int]$ms) { @{ pause = $ms } }
function Move-To([double]$x, [double]$y) { @{ move = @{ x = $x; y = $y } } }
function Down([double]$x, [double]$y) { @{ down = @{ x = $x; y = $y } } }
function Up([double]$x, [double]$y) { @{ up = @{ x = $x; y = $y } } }
function Drag([double]$x0, [double]$y0, [double]$x1, [double]$y1) {
    @((Move-To $x0 $y0), (Down $x0 $y0), (Move-To (($x0 + $x1) / 2) (($y0 + $y1) / 2)), (Move-To $x1 $y1), (Up $x1 $y1))
}

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$dir = Join-Path $Data 'space'
& "$examples\seed.exe" $dir --canvas 2 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }

# Where the seed put its boxes, in the view's pixels. Everything is drawn in
# the clear space below them.
$look = Invoke-Flumen $dir 'look' @()
$snap = @($look | Where-Object { $_ -match '^canvas snapshot=' })[-1]
if ($snap -notmatch 'view=(-?[\d.]+),(-?[\d.]+) zoom=([\d.]+)') { throw "no view in: $snap" }
$viewX = Num $Matches[1]; $viewY = Num $Matches[2]; $zoom = Num $Matches[3]
$boxes = @($look | Where-Object { $_ -match '^canvas-box seq=(\d+) id=\S+ origin=(-?[\d.]+),(-?[\d.]+) width=([\d.]+) height=([\d.]+) ' } | ForEach-Object {
        $null = $_ -match '^canvas-box seq=(\d+) id=\S+ origin=(-?[\d.]+),(-?[\d.]+) width=([\d.]+) height=([\d.]+) '
        [pscustomobject]@{ Seq = [int]$Matches[1]; X = Num $Matches[2]; Y = Num $Matches[3]; W = Num $Matches[4]; H = Num $Matches[5] }
    } | Group-Object Seq | ForEach-Object { $_.Group[-1] } | Sort-Object Seq)
Check ($boxes.Count -eq 2) "the seed made two boxes ($($boxes.Count))"
$bottom = ($boxes | ForEach-Object { ($_.Y + $_.H - $viewY) * $zoom } | Measure-Object -Maximum).Maximum
$top = [Math]::Max($bottom + 60, 40)
$left = 120
$boxMid = @((($boxes[0].X + $boxes[0].W / 2 - $viewX) * $zoom), (($boxes[0].Y + $boxes[0].H / 2 - $viewY) * $zoom))

# 1. R takes the rectangle, a drag draws one, and it stays picked with the tool in hand.
$rect = @($left, $top, ($left + 180), ($top + 90))
Invoke-Flumen $dir 'rectangle' (@((Click 'bar-draw'), (Key 'r')) + (Drag $rect[0] $rect[1] $rect[2] $rect[3]) + @((Click 'chip-fill'), (Click 'panel-fill-hatch'), (Click 'chip-rough'), (Click 'panel-rough-full'), (Click 'chip-dash'), (Click 'panel-dash-dashed'), (Click 'chip-width'), (Click 'bar-thick'), (Key 'escape'), (Key 'escape'))) | Out-Null
$dump = Get-Dump $dir
$shapes = Shapes $dump
Check ($shapes.Count -eq 1 -and $shapes[0] -match ' rectangle canvas ') "R and a drag make one rectangle ($($shapes.Count))"
Check ($shapes[0] -match 'fill=hatch' -and $shapes[0] -match 'rough=full' -and $shapes[0] -match 'dash=dashed' -and $shapes[0] -match 'width=bold') "the panel changed the picked shape ($($shapes[0]))"
if ($shapes[0] -notmatch 'size=([\d.]+),([\d.]+)') { throw 'no size' }
Check ([Math]::Abs((Num $Matches[1]) - 180 / $zoom) -lt 1 -and [Math]::Abs((Num $Matches[2]) - 90 / $zoom) -lt 1) "it is as big as the drag ($($Matches[1]) by $($Matches[2]))"

# A hex code typed into the custom colour's field reaches the picked shape.
# Every key used to drop the pick, and the field with it. A code it can't
# read leaves the keys in the field, so the next one needs no click.
$edgeMid = ($rect[1] + $rect[3]) / 2
$hexPick = @((Move-To $rect[0] $edgeMid), (Down $rect[0] $edgeMid), (Up $rect[0] $edgeMid))
Invoke-Flumen $dir 'hex' ($hexPick + @((Click 'chip-stroke'), (Click 'panel-custom-color'), @{ wait = 'panel-hex' }, (Click 'panel-hex'), @{ text = '#c0' }, (Key 'enter'), @{ text = '#c03a2b' }, (Key 'enter'), (Key 'escape'), (Key 'escape'))) | Out-Null
$hexed = Shapes (Get-Dump $dir)
Check ($hexed.Count -eq 1 -and $hexed[0] -match 'stroke=#c03a2b ') "a typed hex code colours the picked shape ($($hexed[0]))"

# 2. An arrow from the shape's edge to a box joins the two.
$edgeX = $rect[2]; $edgeY = ($rect[1] + $rect[3]) / 2
Invoke-Flumen $dir 'arrow' (@((Click 'bar-draw'), (Key 'a')) + (Drag ($edgeX - 2) $edgeY $boxMid[0] $boxMid[1]) + @((Key 'escape'), (Key 'escape'))) | Out-Null
$lines = Lines (Get-Dump $dir)
Check ($lines.Count -eq 1) "the arrow is one line ($($lines.Count))"
Check ($lines[0] -match ' shape:\d+:\w+:none box:\d+:\w+:arrow ') "its ends sit on the shape and on the box ($($lines[0]))"

# 3. Moving the shape keeps the arrow on it.
Invoke-Flumen $dir 'move' (Drag $rect[0] (($rect[1] + $rect[3]) / 2) ($rect[0] + 60) (($rect[1] + $rect[3]) / 2 + 40)) | Out-Null
$dump = Get-Dump $dir
$moved = Shapes $dump
if ($moved[0] -notmatch 'canvas (-?[\d.]+),(-?[\d.]+) at=(-?[\d.]+),(-?[\d.]+)') { throw 'no place' }
$movedX = (Num $Matches[1]) + (Num $Matches[3]); $movedY = (Num $Matches[2]) + (Num $Matches[4])
if ($shapes[0] -notmatch 'canvas (-?[\d.]+),(-?[\d.]+) at=(-?[\d.]+),(-?[\d.]+)') { throw 'no place' }
$wasX = (Num $Matches[1]) + (Num $Matches[3]); $wasY = (Num $Matches[2]) + (Num $Matches[4])
Check ([Math]::Abs($movedX - $wasX - 60 / $zoom) -lt 1 -and [Math]::Abs($movedY - $wasY - 40 / $zoom) -lt 1) "dragging the shape's edge moves it ($($movedX - $wasX), $($movedY - $wasY))"
Check ((Lines $dump)[0] -match ' shape:\d+:\w+:none box:\d+:\w+:arrow ') 'the arrow stays attached after the move'

# 4. A duplicate goes with one undo, and comes back with Ctrl+D. Undo is the
# session's, so both happen in one launch.
$grip = @(($rect[0] + 60), (($rect[1] + $rect[3]) / 2 + 40))
$pick = @((Move-To $grip[0] $grip[1]), (Down $grip[0] $grip[1]), (Up $grip[0] $grip[1]))
Invoke-Flumen $dir 'duplicate-undo' ($pick + @((Key 'ctrl-d'), (Key 'ctrl-z'))) | Out-Null
Check ((Shapes (Get-Dump $dir)).Count -eq 1) 'one undo takes the copy away'
Invoke-Flumen $dir 'duplicate' ($pick + @((Key 'ctrl-d'))) | Out-Null
Check ((Shapes (Get-Dump $dir)).Count -eq 2) 'Ctrl+D with a shape picked makes a copy'

# 5. Two shapes grouped, then a delete and an undo that bring everything back.
Invoke-Flumen $dir 'group' @((Key 'ctrl-a'), (Key 'ctrl-g')) | Out-Null
$grouped = Shapes (Get-Dump $dir)
Check ($grouped.Count -eq 2 -and @($grouped | Where-Object { $_ -match 'group=true' }).Count -eq 2) "Ctrl+G groups what is picked ($($grouped.Count))"
Invoke-Flumen $dir 'delete' @((Key 'ctrl-a'), (Key 'delete'), (Key 'ctrl-z')) | Out-Null
$back = Get-Dump $dir
Check ((Shapes $back).Count -eq 2 -and (Lines $back).Count -eq 1) "delete and undo bring back every shape and the arrow ($((Shapes $back).Count), $((Lines $back).Count))"

# 6. A restart finds the same drawing.
$before = (Shapes $back) + (Lines $back)
Invoke-Flumen $dir 'restart' @() | Out-Null
$after = Get-Dump $dir
Check ((((Shapes $after) + (Lines $after)) -join '|') -ceq ($before -join '|')) 'a restart keeps every shape and line as it was'

# 7. Markdown export draws the shapes into a drawing image.
$md = Join-Path $Data 'exported.md'
Invoke-Flumen $dir 'export' @(@{ wait = 'tree-note' }, (Click 'row-more'), @{ wait = 'row-menu-export' }, @{ export = $md }) | Out-Null
for ($i = 0; $i -lt 60 -and -not (Test-Path $md); $i++) { Start-Sleep -Milliseconds 100 }
Check (Test-Path $md) 'the note space exports as Markdown'
if (Test-Path $md) {
    $links = @(Select-String -Path $md -Pattern 'drawing-\d+\.png' -AllMatches | ForEach-Object { $_.Matches.Value })
    Check ($links.Count -eq 1) "the export links one drawing image ($($links -join ', '))"
    $png = Get-ChildItem -Path (Join-Path $Data 'exported files') -Filter 'drawing-*.png' -ErrorAction SilentlyContinue | Select-Object -First 1
    Check ($null -ne $png -and $png.Length -gt 1000) "the drawing image holds the shapes ($($png.Length) bytes)"
}

# 8. On a note page a shape stays with its text as a paragraph goes in above it.
$pages = Join-Path $Data 'pages'
& "$examples\seed.exe" $pages --document 1 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seeding the note page failed' }
$draw = @((Click 'bar-draw'), (Key 'o'), @{ down = @{ page = 1; x = 260; y = 260 } }, @{ move = @{ page = 1; x = 330; y = 290 } }, @{ up = @{ page = 1; x = 400; y = 320 } }, (Key 'escape'), (Key 'escape'))
Invoke-Flumen $pages 'page-shape' $draw | Out-Null
$first = Shapes (Get-Dump $pages)
Check ($first.Count -eq 1 -and $first[0] -match ' ellipse text (\d+) (\d+) ') "the ellipse anchors to the text under it ($($first[0]))"
$null = $first[0] -match ' ellipse text (\d+) (\d+) '
$block = [int]$Matches[1]; $at = [int]$Matches[2]
Invoke-Flumen $pages 'page-edit' @((Key 'ctrl-home'), (Key 'enter'), (Key 'enter')) | Out-Null
$later = Shapes (Get-Dump $pages)
Check ($later.Count -eq 1 -and $later[0] -match " ellipse text $($block + 2) $at ") "two new paragraphs above carry the shape down with its character ($($later[0]))"

$db = & "$examples\check_db.exe" $dir
Check ($db -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the database is clean ($db)"

if ($script:failures) { "check-drawing failed: $($script:failures) of $($script:passes + $script:failures)"; exit 1 }
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
"check-drawing passed: $($script:passes) checks"
