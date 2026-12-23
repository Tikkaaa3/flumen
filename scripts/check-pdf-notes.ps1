# The smoke check of annotating PDFs, in the running app, about ten steps on
# the main path: on a generated PDF that holds another app's annotation,
# draw with the pen, the highlighter, the rectangle, diamond, and ellipse,
# the line, and the arrow, and erase a stroke with the stroke eraser;
# highlight, underline, and strike out the PDF's own text; type a note with
# the text tool. The tab and the row show the dot, and the file's bytes are
# unchanged. Then Save writes every mark into the file as a standard
# annotation with its own appearance, which PDFium alone draws, and the dot
# goes. After a restart Flumen's own annotations open again as editable
# marks: a shape moves, a markup changes colour, a stroke is erased, and
# the other app's annotation is deleted; Save a copy writes an annotated
# copy elsewhere. A restart finds the same marks. Last, a file changed by
# another app makes Save ask first, and a kept copy saves as a new copy.
# Then undo and redo by keys on the pages: marks on the text, the drawing
# under them, and the other app's annotation; and Select all of a PDF whose
# later pages were never in view.
#   pwsh -File scripts/check-pdf-notes.ps1
# It sends no input through Windows and never takes the foreground. Every
# launch passes --no-activate and --no-companion, drives the window with
# --replay, and reads --report-pdf.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-pdf-notes')
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

& "$PSScriptRoot\fetch-pdfium.ps1"
cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$utf8 = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = $utf8

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}

function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 150, [int]$quitAfter = 800) {
    $t = 0
    $timed = foreach ($s in $steps) {
        if ($s.Contains('pause')) { $t += $s.pause; continue }
        $s.at = $t; $t += $gap; $s
    }
    $timed = @($timed) + @{ at = $t - $gap + $quitAfter; quit = $true }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
    $path
}

function Invoke-Flumen([string]$dir, [string]$replay) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    # The notes bar starts folded. These replays click its rows, so
    # each launch starts as someone who left it open, keeping the saved tabs.
    $barFile = Join-Path $dir 'tabs.json'
    & { New-Item -ItemType Directory -Force $dir | Out-Null
        $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
        $saved['notes_bar'] = $true
        [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--window-size', '1280x900', '--replay', $replay, '--report-pdf', '--report-ink')) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(90000)) { throw "flumen did not quit after $replay" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    $err = $stderr.Result.Trim()
    if ($p.ExitCode -ne 0 -or $err) { throw "flumen exited $($p.ExitCode) after ${replay}: $err" }
    @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

function Click([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Pause([int]$ms) { @{ pause = $ms } }
# A press at `from` on page 1, moved to `to` and let go, in points from the
# page's top-left corner, as the mouse does.
function Drag([double[]]$from, [double[]]$to) { @{ pdf = 'drag'; page = 0; from = $from; to = $to } }
function Ran([string[]]$lines, [object[]]$steps) {
    @($lines | Where-Object { $_ -like 'replay step=*' }).Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1
}
function Lines([string[]]$lines, [string]$like) { @($lines | Where-Object { $_ -like $like }) }
# The PDF pane's state when the app quit, and one of its fields.
function View([string[]]$lines) { Lines $lines 'pdf-view *' | Select-Object -Last 1 }
function Field([string]$view, [string]$name) {
    if ($view -match "(?:^| )$name=(\S*)") { $Matches[1] } else { '' }
}
function Hash([string]$path) { (Get-FileHash -Algorithm SHA256 $path).Hash.ToLowerInvariant() }
# PDFium alone, with nothing of Flumen's, renders the file and lists its
# annotations.
function Render([string]$pdf, [string]$prefix) { @(& "$examples\render_pdf.exe" $pdf $prefix 900) }
function Count-Marks([string]$view) {
    [int](Field $view 'strokes') + [int](Field $view 'shapes') + [int](Field $view 'lines') + [int](Field $view 'notes') + [int](Field $view 'markups')
}
# Whether a PNG has pixels of a colour, within a tolerance, in a box.
Add-Type -AssemblyName System.Drawing
function Has-Color([string]$png, [int[]]$box, [scriptblock]$is) {
    $bmp = [Drawing.Bitmap]::FromFile($png)
    try {
        for ($y = $box[1]; $y -lt $box[3]; $y += 2) {
            for ($x = $box[0]; $x -lt $box[2]; $x += 2) {
                $c = $bmp.GetPixel($x, $y)
                if (& $is $c) { return $true }
            }
        }
        $false
    } finally { $bmp.Dispose() }
}

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$files = Join-Path $Data 'files'
New-Item -ItemType Directory -Force $files | Out-Null
$paper = Join-Path $files 'paper.pdf'
$copy = Join-Path $files 'copy.pdf'
$keptFile = Join-Path $files 'kept.pdf'
& "$examples\make_pdf.exe" $paper 3 foreign | Out-Null
& "$examples\make_pdf.exe" $keptFile 2 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'make_pdf failed' }
$original = Hash $paper
$dir = Join-Path $Data 'data'

# 1. Draw with each tool, mark the text, and type a note; quit without saving.
$steps = @(
    Wait 'home-content'
    @{ pdf = 'open'; path = $paper }; Wait 'pdf-ready'; Pause 400
    # The draw row, then each tool on the right of the first page.
    Click 'bar-draw'; Pause 200
    Key 'p'; Drag @(330, 240) @(420, 262); Pause 150
    Key 'h'; Drag @(330, 285) @(450, 285); Pause 150
    Key 'r'; Drag @(440, 228) @(540, 278); Pause 150
    Key 'd'; Drag @(440, 300) @(540, 350); Pause 150
    Key 'o'; Drag @(330, 305) @(420, 355); Pause 150
    Key 'l'; Drag @(330, 380) @(430, 380); Pause 150
    Key 'a'; Drag @(450, 375) @(540, 415); Pause 150
    # A stroke drawn and then rubbed out whole by the stroke eraser.
    Key 'p'; Drag @(100, 400) @(200, 420); Pause 150
    Key 'x'; Drag @(150, 385) @(150, 435); Pause 150
    Click 'bar-done'; Pause 300
    # 2. The PDF's own text: highlight, underline, and strike out a line each.
    Drag @(74, 117) @(300, 117); Click 'pdf-highlight'; Pause 200
    Drag @(74, 149) @(300, 149); Click 'pdf-underline'; Pause 200
    Drag @(74, 181) @(300, 181); Click 'pdf-strike'; Pause 200
    # 3. A note typed with the text tool.
    Click 'bar-text-tool'; Drag @(80, 210) @(80, 210); Text 'A typed note'; Pause 200
    # Escape leaves the note, and again closes the text row.
    Key 'escape'; Key 'escape'; Pause 300
    # 4. The dot on the tab and the bar, and Save to file in the row's menu.
    Wait 'tab-behind' 0; Wait 'pdf-behind'
    Wait 'tree-note' 0; @{ click = 'tree-note'; nth = 0; button = 'right' }; Wait 'row-menu-save'; Key 'escape'; Pause 200
)
$run = Invoke-Flumen $dir (Save-Replay 'draw' $steps)
Check (Ran $run $steps) "the drawing replay ran all its steps and quit ($(@(Lines $run 'replay step=*').Count) step lines)"
$view = View $run
Check ((Field $view 'strokes') -eq '2' -and (Field $view 'shapes') -eq '3' -and (Field $view 'lines') -eq '2') "the pen and the highlighter, three shapes, a line and an arrow draw on the page, and the erased stroke is gone ($view)"
Check ((Lines $run 'pdf-marked kind=highlight count=1').Count -eq 1 -and (Lines $run 'pdf-marked kind=underline count=1').Count -eq 1 -and (Lines $run 'pdf-marked kind=strike count=1').Count -eq 1 -and (Field $view 'markups') -eq '3') 'selected text is highlighted, underlined, and struck out'
Check ((Field $view 'notes') -eq '1') 'the text tool types a note on the page'
# A new PDF's marks hold no blocks, which once kept the ink it opened with
# until a second stroke changed it: the first stroke showed only after the
# second. Each stroke paints in its editor's next frame, before the next press.
$landed = Lines $run 'ink-landed *'
Check ($landed.Count -eq 3 -and @($landed | Where-Object { $_ -match ' frames=1 ms=[\d.]+ late=no$' }).Count -eq 3) "on a PDF every stroke, the first one included, paints in the frame after pen-up ($($landed -join '; '))"
Check ((Field $view 'behind') -eq 'true') 'the tab and the bar show the dot, and the row''s menu offers Save to file'
Check ((Hash $paper) -eq $original) 'until Save, the file on disk is byte for byte unchanged'
$drawn = Count-Marks $view

# 5. A restart keeps the marks and the dot; Save writes them into the file.
$steps = @(
    Wait 'pdf-ready'; Pause 500; Wait 'pdf-behind'
    # A click on a blank part of the page gives the pages the keys.
    Drag @(560, 60) @(560, 60); Key 'ctrl-s'; Pause 1200
    Wait 'pdf-ready'
)
$run = Invoke-Flumen $dir (Save-Replay 'save' $steps)
Check (Ran $run $steps) 'the save replay ran all its steps and quit'
$view = View $run
Check ((Count-Marks $view) -eq $drawn) "a restart brings back every mark ($view)"
$saved = @(Lines $run 'pdf-saved *')
Check ($saved.Count -eq 1 -and (Field $view 'behind') -eq 'false') "Ctrl+S saves and the dot goes ($($saved -join '; '))"
$savedHash = Hash $paper
Check ($savedHash -ne $original -and ($saved[0] -like "*hash=$savedHash")) "the file now holds the saved bytes, and the note took their hash ($savedHash)"
Check (@(Get-ChildItem $files -Filter '*.tmp' -Force).Count -eq 0) 'the save left no temporary file'
$listed = Render $paper (Join-Path $Data 'saved')
$ours = @($listed | Where-Object { $_ -like 'annot page=1 * flumen=true' })
$theirs = @($listed | Where-Object { $_ -like 'annot page=1 type=Square flumen=false' })
Check ($ours.Count -eq $drawn -and $theirs.Count -eq 1) "the file holds each mark as a standard annotation and keeps the other app's ($($ours.Count) of $drawn; $($listed -join ', '))"
$png = Join-Path $Data 'saved-1.png'
$redInk = { param($c) $c.R -gt 150 -and $c.G -lt 120 -and $c.B -lt 120 }
$dark = { param($c) $c.R -lt 100 -and $c.G -lt 100 -and $c.B -lt 100 }
$yellow = { param($c) $c.R -gt 200 -and $c.G -gt 180 -and $c.B -lt 170 }
# The rendered page is 900 wide for 612 points.
$k = 900 / 612
function Box([double[]]$pt) { @([int]($pt[0] * $k), [int]($pt[1] * $k), [int]($pt[2] * $k), [int]($pt[3] * $k)) }
Check ((Has-Color $png (Box @(440, 225, 545, 282)) $dark) -and (Has-Color $png (Box @(74, 110, 300, 124)) $yellow)) 'PDFium alone draws the rectangle and the highlight where they were made'

# 6. Reopened: move a shape, recolour a markup, erase a stroke, delete the
# other app's annotation, and Save a copy.
$before = $view
$steps = @(
    Wait 'pdf-ready'; Pause 600
    # The rectangle, dragged by its left edge.
    Drag @(440, 250) @(470, 270); Pause 200
    # The highlight, picked with a click, turns green.
    Drag @(150, 117) @(150, 117); Pause 150; Click 'pdf-color-1'; Pause 150; Key 'escape'
    # The pen stroke, rubbed out.
    Click 'bar-draw'; Key 'x'; Drag @(375, 225) @(375, 275); Click 'bar-done'; Pause 200
    # The other app's square, picked with a click and deleted.
    Drag @(490, 172) @(490, 172); Pause 150; Click 'pdf-delete-picked'; Pause 800
    Wait 'pdf-ready'
    @{ pdf = 'answer'; path = $copy }; Click 'note-more'; Wait 'note-menu-save-copy'; Click 'note-menu-save-copy'; Pause 1200
)
$run = Invoke-Flumen $dir (Save-Replay 'edit' $steps)
Check (Ran $run $steps) 'the editing replay ran all its steps and quit'
Check ((Lines $run "pdf-scanned flumen=$drawn taken-out=true").Count -ge 1) "Flumen's own annotations open again as its marks, not drawn twice ($(@(Lines $run 'pdf-scanned *') -join '; '))"
$view = View $run
Check ((Field $view 'shapes-at') -ne (Field $before 'shapes-at') -and (Field $view 'shapes') -eq '3') "a reopened shape moves ($(Field $before 'shapes-at') to $(Field $view 'shapes-at'))"
Check ((Field $view 'markup-colors') -like '*highlight:#3cc85a*') "a reopened markup changes colour ($(Field $view 'markup-colors'))"
Check ((Field $view 'strokes') -eq '1') 'a reopened stroke is erased'
Check ((Lines $run 'pdf-foreign-deleted *').Count -eq 1 -and (Field $view 'dropped') -eq '1' -and (Field $view 'foreign') -eq '0') "another app's annotation is deleted from the view"
Check ((Lines $run 'pdf-copy-saved *').Count -eq 1 -and (Test-Path $copy)) 'Save a copy writes an annotated copy elsewhere'
$copied = Render $copy (Join-Path $Data 'copy')
$after = Count-Marks $view
Check (@($copied | Where-Object { $_ -like '* flumen=true' }).Count -eq $after -and @($copied | Where-Object { $_ -like 'annot page=1 * flumen=false' }).Count -eq 0 -and @($copied | Where-Object { $_ -like '* flumen=false' }).Count -eq 2 -and (Hash $paper) -eq $savedHash) "the copy holds the marks as they are now and not the deleted annotation, and the file itself is unchanged ($($copied -join ', '))"

# 7. A restart finds the same marks, still behind the file.
$steps = @( Wait 'pdf-ready'; Pause 600 )
$run = Invoke-Flumen $dir (Save-Replay 'again' $steps)
$again = View $run
Check ((Field $again 'shapes-at') -eq (Field $view 'shapes-at') -and (Field $again 'markup-colors') -eq (Field $view 'markup-colors') -and (Count-Marks $again) -eq $after -and (Field $again 'behind') -eq 'true') "after a restart every mark is as it was left ($again)"

# 8. Another app changes the linked file: Save asks, and writes into it only
# when told. A kept PDF saves as a new copy.
& "$examples\make_pdf.exe" $paper 3 'changed=1' | Out-Null
$changed = Hash $paper
$steps = @(
    Wait 'pdf-ready'; Pause 600
    Drag @(560, 60) @(560, 60); Key 'ctrl-s'; Wait 'pdf-save-changed'; Pause 200
    Click 'pdf-save-anyway'; Pause 1200
    @{ pdf = 'open'; path = $keptFile; keep = $true }; Pause 500; Wait 'pdf-ready'; Pause 400
    Click 'bar-draw'; Key 'r'; Drag @(300, 300) @(400, 360); Click 'bar-done'; Pause 200
    Key 'ctrl-s'; Pause 1500
)
$run = Invoke-Flumen $dir (Save-Replay 'changed' $steps)
Check (Ran $run $steps) 'the last replay ran all its steps and quit'
Check ((Lines $run 'pdf-save-changed').Count -eq 1) 'a file another app changed makes Save ask first'
$hashes = @(Lines $run 'pdf-saved *')
Check ($hashes.Count -eq 2 -and (Hash $paper) -ne $changed) "told to, Save writes into the changed file, and a kept PDF saves too ($($hashes -join '; '))"
$keptHash = ($hashes[1] -replace '.*hash=', '')
$store = Join-Path $dir 'pdfs'
Check ((Test-Path (Join-Path $store $keptHash)) -and @(Get-ChildItem $store -File | Where-Object { $_.Name -notlike '*.part' }).Count -eq 1) "the kept copy is stored under its new hash and the old copy goes ($(@(Get-ChildItem $store -File).Name -join ', '))"

# 9. Ctrl+Z on the pages, with the keys where the button pressed left them,
# takes back the last mark whatever its kind, and Ctrl+Y puts it back. Copy
# and a mark on Select all take every page, read or not, as one undo step.
$long = Join-Path $files 'long.pdf'
& "$examples\make_pdf.exe" $long 20 foreign | Out-Null
$steps = @(
    Wait 'home-content'
    @{ pdf = 'open'; path = $long }; Wait 'pdf-ready'; Pause 500
    Click 'bar-draw'; Pause 200; Key 'p'; Drag @(330, 240) @(420, 262); Pause 150; Click 'bar-done'; Pause 300
    # A highlight, undone at once: the drawing before it stays.
    Drag @(74, 117) @(300, 117); Click 'pdf-highlight'; Pause 200; Key 'ctrl-z'; Pause 200
    # An underline turned green, then deleted: both undone, it is as it was.
    Drag @(74, 149) @(300, 149); Click 'pdf-underline'; Pause 200
    Drag @(150, 149) @(150, 149); Pause 150; Click 'pdf-color-1'; Pause 150; Click 'pdf-delete-picked'; Pause 200
    Key 'ctrl-z'; Key 'ctrl-z'; Pause 200
    # The other app's square, deleted and back.
    Drag @(490, 172) @(490, 172); Pause 150; Click 'pdf-delete-picked'; Pause 800; Wait 'pdf-ready'
    Key 'ctrl-z'; Pause 800; Wait 'pdf-ready'
    Key 'ctrl-a'; Key 'ctrl-c'; Pause 600
    Click 'pdf-strike'; Pause 600; Key 'ctrl-z'; Pause 200
    # The underline goes, and comes back.
    Key 'ctrl-z'; Pause 150; Key 'ctrl-y'; Pause 300
)
$run = Invoke-Flumen (Join-Path $Data 'undo') (Save-Replay 'undo' $steps)
Check (Ran $run $steps) 'the undo replay ran all its steps and quit'
$view = View $run
Check ((Field $view 'strokes') -eq '1') "undo takes back the highlight and not the drawing under it ($view)"
Check ((Field $view 'markup-colors') -eq 'underline:#1e6fd9') 'undo brings back a deleted mark and its colour, and redo an undone one'
Check ((Lines $run 'pdf-foreign-deleted *').Count -eq 1 -and (Field $view 'dropped') -eq '0' -and (Field $view 'foreign') -eq '1') "undo brings back another app's deleted annotation"
$copied = @(Lines $run 'pdf-copied *')
$pages = @(1..20 | Where-Object { $copied[0] -like "*Page $_ of the sample*" })
Check ($copied.Count -eq 1 -and $pages.Count -eq 20) "Select all copies the text of every page ($($pages.Count) of 20)"
Check ((Lines $run 'pdf-marked kind=strike count=20').Count -eq 1) "Select all marks every page ($(@(Lines $run 'pdf-marked kind=strike*') -join '; '))"

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
"$script:passes passed, $script:failures failed"
if ($script:failures -gt 0) { exit 1 }
