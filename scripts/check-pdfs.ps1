# The smoke check of PDFs, in the running app, about ten steps on the main
# path: a generated 12-page PDF opened linked, as a drop does, and a second
# one kept as a copy; scroll, zoom, and fit to width; a line selected with
# the mouse and copied; Ctrl+F finding a word on page 3; Ctrl+K finding the
# PDF by that word; a tag and a star from its row's menu; Settings' Storage
# listing the kept copy. Then the linked file moves, and Locate finds it
# again with its tag and star; the kept PDF goes to the Trash and is deleted
# for good, which removes its copy; and a restart finds the same notes.
# Then a 300-page PDF: its page number as it scrolls, zooms and finds, going
# to a page by its number, and its scrollbar dragged from end to end, with
# the pages drawn and held on the way counted; and the page number's label
# while the page bar is away.
#   pwsh -File scripts/check-pdfs.ps1
# It sends no input through Windows and never takes the foreground. Every
# launch passes --no-activate and --no-companion, drives the window with
# --replay, and reads --report-focus and --report-pdf.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-pdfs'),
    # The toolbar style to run in, dock or ribbon (--toolbar); the setting by default.
    [ValidateSet('', 'dock', 'ribbon')][string]$Toolbar = ''
)
$styleArgs = if ($Toolbar) { @('--toolbar', $Toolbar) } else { @() }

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

function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 150, [int]$quitAfter = 600) {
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
    foreach ($a in $styleArgs) { $psi.ArgumentList.Add($a) }
    # The notes bar starts folded. These replays click its rows, so
    # each launch starts as someone who left it open, keeping the saved tabs.
    $barFile = Join-Path $dir 'tabs.json'
    & { New-Item -ItemType Directory -Force $dir | Out-Null
        $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
        $saved['notes_bar'] = $true
        [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-focus', '--report-pdf')) { $psi.ArgumentList.Add($a) }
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
function RightClick([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth; button = 'right' } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Pause([int]$ms) { @{ pause = $ms } }
function Ran([string[]]$lines, [object[]]$steps) {
    @($lines | Where-Object { $_ -like 'replay step=*' }).Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1
}
function Lines([string[]]$lines, [string]$like) { @($lines | Where-Object { $_ -like $like }) }
function Rows([string[]]$lines, [string]$title) {
    @($lines | Where-Object { $_ -like "spaces-row * title=`"$title`" *" })
}
# The rows of the last notes list the report drew outside the Trash.
function Last-Rows([string[]]$lines) {
    $rows = @()
    $inList = $false
    foreach ($line in $lines) {
        if ($line -like 'spaces-list snapshot=* view=spaces *') { $rows = @(); $inList = $true }
        elseif ($line -like 'spaces-list snapshot=*') { $inList = $false }
        elseif ($inList -and $line -like 'spaces-row *') { $rows += $line }
    }
    $rows
}
function Dump([string]$dir) { @(& "$examples\dump.exe" $dir 2>$null) }

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$files = Join-Path $Data 'files'
$moved = Join-Path $Data 'moved'
New-Item -ItemType Directory -Force $files, $moved | Out-Null
$paper = Join-Path $files 'paper.pdf'
$kept = Join-Path $files 'kept.pdf'
& "$examples\make_pdf.exe" $paper 12 'zebra=3' | Out-Null
& "$examples\make_pdf.exe" $kept 4 'walrus=2' | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'make_pdf failed' }
$keptHash = (Get-FileHash -Algorithm SHA256 $kept).Hash.ToLowerInvariant()
$dir = Join-Path $Data 'data'

$steps = @(
    Wait 'home-content'
    # 1. The 12-page PDF, linked, as a drop from Explorer opens it.
    @{ pdf = 'open'; path = $paper }; Wait 'pdf-ready'; Pause 300
    # 2. Scroll, zoom in twice, and Fit width in the Zoom dialog.
    @{ scroll = 'pdf-view'; notches = 12 }; Pause 300
    # The bar slid away while scrolling down; a little scrolling up shows it.
    Key 'ctrl-='; Pause 150; Key 'ctrl-='; Pause 300
    @{ scroll = 'pdf-view'; notches = -1 }; Wait 'zoom-percent'; Click 'zoom-percent'; Wait 'zoom-fit'; Click 'zoom-fit'; Pause 300
    # 3. The first page's heading selected with the mouse and copied.
    Key 'ctrl-home'; Pause 400
    @{ pdf = 'drag'; page = 0; from = @(70, 75); to = @(205, 75) }; Key 'ctrl-c'; Pause 200
    # 4. Ctrl+F finds the word on page 3.
    Key 'ctrl-f'; Text 'zebra'; Pause 600; Key 'escape'; Pause 200
    # 5. Ctrl+K finds the PDF by that word.
    Key 'ctrl-k'; Text 'zebra'; Pause 700; Key 'escape'; Pause 200
    # 6. A star and a tag from the row's menu.
    Wait 'tree-note' 0; RightClick 'tree-note' 0; Wait 'row-menu-star'; Click 'row-menu-star'; Pause 200
    RightClick 'tree-note' 0; Wait 'row-menu-tags'; Click 'row-menu-tags'; Wait 'tag-picker-field'
    Text 'papers'; Wait 'tag-picker-typed' 6; Key 'enter'; Pause 200; Key 'escape'; Pause 200
    # 7. The second PDF, kept as a copy in Flumen.
    @{ pdf = 'open'; path = $kept; keep = $true }; Pause 400; Wait 'pdf-ready'; Pause 300
    # 8. Storage lists the copy.
    Click 'rail-gear'; Wait 'settings-section' 5; Click 'settings-section' 5; Wait 'storage-copy' 0; Pause 300; Key 'escape'; Pause 200
)
$run = Invoke-Flumen $dir (Save-Replay 'first' $steps)
Check (Ran $run $steps) "the first replay ran all its steps and quit ($(@(Lines $run 'replay step=*').Count) step lines)"
Check ((Lines $run 'pdf-added kind=new changed=false').Count -eq 2) 'both PDFs open as new PDF notes'
$first = Lines $run 'pdf-first-page *'
Check ($first.Count -ge 1) "the first page renders off the main thread and shows ($($first -join '; '))"
$zooms = Lines $run 'pdf-zoom *'
Check ($zooms.Count -ge 3 -and $zooms[-1] -like '*fit=true') "two zoom steps, then Fit to width ($($zooms -join '; '))"
Check ((Lines $run 'pdf-copied "Page 1 of the sample"').Count -eq 1) "the heading selected with the mouse is copied ($(@(Lines $run 'pdf-copied *') -join '; '))"
Check ((Lines $run 'pdf-find query="zebra" matches=1').Count -ge 1 -and (Lines $run 'pdf-match query="zebra" page=2').Count -ge 1) 'Ctrl+F finds the word once, on page 3'
$hits = Lines $run 'search-row * kind=pdf * title="paper" at=page:2 *'
Check ($hits.Count -ge 1) "Ctrl+K finds the PDF by its text, on page 3 ($(@(Lines $run 'search-row *') | Select-Object -Last 1))"
$row = Rows $run 'paper.pdf' | Select-Object -Last 1
Check ($row -like '* kind=pdf star=true tags=`["papers"`] *') "the PDF's row shows its icon's kind, its star, and its tag ($row)"
Check ((Lines $run 'probes-painted names=*storage-copy*').Count -eq 1) "Settings' Storage lists the kept copy"
$copies = @(Get-ChildItem (Join-Path $dir 'pdfs') -File -ErrorAction SilentlyContinue | ForEach-Object Name)
Check (($copies -join ',') -eq $keptHash) "the data folder holds one copy, the kept PDF's, named by its hash; the linked PDF has none ($($copies -join ','))"

# 9. The linked file moves, and Locate finds it again.
Move-Item $paper (Join-Path $moved 'paper.pdf')
$steps = @(
    Wait 'note-name'
    Wait 'tree-note' 1; Click 'tree-note' 1; Wait 'pdf-missing'; Pause 200
    @{ pdf = 'answer'; path = (Join-Path $moved 'paper.pdf') }; Click 'pdf-locate'; Pause 300; Wait 'pdf-ready'; Pause 300
    # 10. The kept PDF to the Trash, then deleted for good after a second press.
    RightClick 'tree-note' 0; Wait 'row-menu-trash'; Click 'row-menu-trash'; Pause 300
    Click 'notes-filter'; Wait 'filter-toggle' 4; Click 'filter-toggle' 4; Pause 300
    Wait 'row-delete' 0; Click 'row-delete' 0; Pause 200; Click 'row-delete' 0; Pause 600
    Click 'filter-toggle' 4; Pause 300
)
$run = Invoke-Flumen $dir (Save-Replay 'locate' $steps)
Check (Ran $run $steps) "the second replay ran all its steps and quit ($(@(Lines $run 'replay step=*').Count) step lines)"
Check ((Lines $run 'pdf-locate Some(Taken)').Count -eq 1) 'Locate takes the moved file at once, since its bytes are the same'
$row = Rows $run 'paper.pdf' | Select-Object -Last 1
Check ($row -like '* kind=pdf star=true tags=`["papers"`] *') "the found PDF keeps its star and its tag ($row)"
$view = Lines $run 'pdf-view space="paper" state=ready *'
Check ($view.Count -eq 1) "the found PDF shows its pages ($(@(Lines $run 'pdf-view *') -join '; '))"
$last = Last-Rows $run
Check ($last.Count -ge 1 -and @($last | Where-Object { $_ -like '* title="kept.pdf" *' }).Count -eq 0) "the kept PDF is gone from the list ($($last -join ' | '))"
$deadline = [DateTime]::Now.AddSeconds(5)
while ((Test-Path (Join-Path $dir "pdfs\$keptHash")) -and [DateTime]::Now -lt $deadline) { Start-Sleep -Milliseconds 100 }
Check (-not (Test-Path (Join-Path $dir "pdfs\$keptHash"))) 'deleting the kept PDF for good removed its copy'

# 11. A restart finds the same notes, and the database is whole.
$steps = @(Wait 'note-name'; Pause 500)
$run = Invoke-Flumen $dir (Save-Replay 'restart' $steps)
Check (Ran $run $steps) 'the restart ran'
$dump = Dump $dir
$paperLine = @($dump | Where-Object { $_ -like 'space "paper" pdf *' })
Check ($paperLine.Count -eq 1 -and $paperLine[0] -like '*pages=12 kept=false*' -and $paperLine[0] -like "*moved*paper.pdf*") "after a restart the PDF note points at the file where Locate found it ($paperLine)"
Check (@($dump | Where-Object { $_ -like 'space "kept"*' }).Count -eq 0) 'the PDF deleted for good stays gone'
$row = Rows $run 'paper.pdf' | Select-Object -Last 1
Check ($row -like '* kind=pdf star=true tags=`["papers"`] *') "the restart keeps its star and tag ($row)"
$db = & "$examples\check_db.exe" $dir
Check ($db -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the database is clean ($db)"

# 12. A long PDF's page number, and going to a page by its number. The
# report's lines come in the order things happened.
$long = Join-Path $files 'long.pdf'
& "$examples\make_pdf.exe" $long 300 'needle=250' | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'make_pdf failed' }
$dir = Join-Path $Data 'long'
$ribbon = $Toolbar -eq 'ribbon'
function GoTo([string]$typed, [string]$then = 'enter') { Key 'alt-g'; Wait 'page-field'; Text $typed; Key $then; Pause 250 }
$steps = @(
    Wait 'home-content'
    @{ pdf = 'open'; path = $long }; Wait 'pdf-ready'; Pause 300
    Key 'end'; Pause 250; Key 'home'; Pause 250
    GoTo '150'
    # Escape, and what is no number, move nothing.
    GoTo '20' 'escape'
    GoTo 'abc'
    GoTo '999'; GoTo '0'
    # The number itself, once a little scrolling up brings the bar back.
    GoTo '60'
    @{ scroll = 'pdf-view'; notches = -1 }; Wait 'page-number'; Pause 250; Click 'page-number'; Wait 'page-field'; Text '42'; Key 'enter'; Pause 250
    # Zooming keeps the page, and a page of wheel turns goes on to the next.
    Key 'ctrl-='; Pause 250; Key 'ctrl--'; Pause 250
    foreach ($k in 1..6) { @{ scroll = 'pdf-view'; notches = 2 } }; Pause 250
    Key 'ctrl-f'; Text 'needle'; Pause 900; Key 'escape'; Pause 250
    Key 'ctrl-w'; Pause 300
)
$run = Invoke-Flumen $dir (Save-Replay 'pages' $steps)
Check (Ran $run $steps) 'the replay of the long PDF ran'
$top = if ($ribbon) { 24 } else { 50 }
$went = (Lines $run 'pdf-went *') -join '; '
$wanted = @("typed=`"150`" page=150 top=$top", 'typed="abc" page=-', 'typed="999" page=300 top=*', 'typed="0" page=1 top=*',
    "typed=`"60`" page=60 top=$top", "typed=`"42`" page=42 top=$top" | ForEach-Object { "pdf-went $_" }) -join '; '
Check ($went -like $wanted) "a typed page shows from its top, one outside the PDF is the nearest, no number goes nowhere, and Escape sends none ($went)"
$pages = @(Lines $run 'pdf-page *' | ForEach-Object { if ($_ -match '^pdf-page page=(\d+) of=300 ') { $Matches[1] } })
Check (($pages -join ',') -match '^1,300,1,150,300,1,60,(59,)?42,43,250$') "the page number follows End, Home, the pages gone to, a scroll, a zoom, and Find ($($pages -join ','))"

# 13. A search hit in the closed PDF opens it on the hit's page. Then its
# scrollbar, dragged to the end, back to the start, and slowly down through
# the pages.
$drag = { param([int]$by, [int]$after = 400) @{ press = 'vscroll-thumb'; by = @(0, $by); after = $after } }
$steps = @(
    Wait 'home-content'; Key 'ctrl-k'; Text 'needle'; Pause 900; Key 'enter'; Wait 'pdf-ready'; Pause 500
    & $drag 3000; Pause 400
    & $drag -3000; Pause 400
    foreach ($k in 1..12) { & $drag 30 0 }
    Pause 600
    GoTo '7'
)
$run = Invoke-Flumen $dir (Save-Replay 'drag' $steps 60)
Check (Ran $run $steps) 'the scrollbar''s replay ran'
$lines = Lines $run 'pdf-page *'
$pages = @($lines | ForEach-Object { if ($_ -match '^pdf-page page=(\d+) of=300 ') { [int]$Matches[1] } })
Check (($pages -join ',') -match '^250,(2\d\d|300),') "a search hit opens the closed PDF on its page ($(($pages | Select-Object -First 3) -join ','))"
$end = [Array]::IndexOf($pages, 300)
$start = if ($end -ge 0) { [Array]::IndexOf($pages, 1, $end) } else { -1 }
Check ($end -gt 0 -and $start -gt $end) "dragging the scrollbar reaches the last page and then the first ($($pages -join ','))"
# Scrolling down sends the page bar away, so only the drag can hold it.
$shown = @($lines | Select-Object -Skip ($start + 1) | Where-Object { $_ -like '* shown=true' }).Count
Check ($start -gt 0 -and $shown -ge 10) "the page number shows while the scrollbar is dragged down (on $shown pages)"
$passed = $pages[-2]
Check ($pages.Count -gt 40 -and $passed -gt 100 -and $pages[-1] -eq 7) "a slow drag counts its way down the pages, to $passed"
$drawn = @(Lines $run 'pdf-renders *')
$ok = $drawn.Count -eq 1 -and $drawn[0] -match 'count=(\d+) .* most-held-mb=([\d.]+)$'
Check ($ok -and [int]$Matches[1] -lt 300 -and [double]::Parse($Matches[2], [Globalization.CultureInfo]::InvariantCulture) -le 192) "the drags draw only pages still in view, within the 192 MB for drawn pages ($drawn)"
$view = @(Lines $run 'pdf-view space="long" *')
Check ($view.Count -eq 1 -and $view[0] -like '* page=7' -and $view[0] -notlike '* rendered=0 *') "after the drags the page gone to is drawn ($($view -join '; '))"

# 14. A PDF that fits its pane has its page number and no scrollbar. It
# opens again at the small zoom it was left at.
$short = Join-Path $files 'short.pdf'
& "$examples\make_pdf.exe" $short 1 | Out-Null
$dir = Join-Path $Data 'short'
$steps = @(Wait 'home-content'; @{ pdf = 'open'; path = $short }; Wait 'pdf-ready'; Pause 300; foreach ($k in 1..8) { Key 'ctrl--' }; Pause 1200)
$run = Invoke-Flumen $dir (Save-Replay 'short' $steps)
Check ((Lines $run 'probes-painted names=*,vscroll,*').Count -eq 1) 'a page taller than the pane has a scrollbar'
$steps = @(Wait 'pdf-ready'; Pause 500)
$run = Invoke-Flumen $dir (Save-Replay 'short-again' $steps)
$painted = @(Lines $run 'probes-painted names=*,page-number,*')
Check ($painted.Count -eq 1 -and $painted[0] -notlike '*,vscroll,*') "a page that fits has no scrollbar ($painted)"

# 15. While the page bar is away the page number shows as a label: as the
# pages move by the wheel, a key, autoscroll, a page typed, Find and End, and
# not once they rest. It goes as the bar comes back, and never paints in a
# frame with the bar's own number. The Ribbon keeps its number, so it has none.
$dir = Join-Path $Data 'label'
$down = @{ scroll = 'pdf-view'; notches = 3 }
$steps = @(
    Wait 'home-content'; @{ pdf = 'open'; path = $long }; Wait 'pdf-ready'; Pause 300
    foreach ($k in 1..6) { $down.Clone() }; Pause 2200
    Key 'pagedown'; Pause 300; @{ scroll = 'pdf-view'; notches = -1 }; Pause 2200
    GoTo '150'; Pause 2200
    @{ click = 'pdf-view'; button = 'middle' }; @{ hover = 'pdf-view'; by = @(0, 120) }; Pause 2400; Key 'escape'; Pause 2200
    Key 'ctrl-f'; Text 'needle'; Pause 2700; Key 'escape'
    Key 'end'; Pause 3500
)
$run = Invoke-Flumen $dir (Save-Replay 'label' $steps)
Check (Ran $run $steps) 'the label''s replay ran'
$label = @(Lines $run 'pdf-label shown=*')
$twice = @(Lines $run 'pdf-label twice').Count
if ($ribbon) {
    Check ($label.Count -eq 0) "the Ribbon's page number has no second one over the pages ($($label -join '; '))"
} else {
    $on = @($label | ForEach-Object { if ($_ -match 'shown=true page=(\d+)') { [int]$Matches[1] } })
    Check ($on.Count -eq 6 -and $on[2] -eq 150 -and $on[3] -in 150, 151 -and $on[4] -eq 250 -and $on[5] -eq 300) "with the bar away the page number shows as the pages scroll down and jump (on $($on -join ','))"
    $off = @($label | ForEach-Object { if ($_ -match 'moved-ms-ago=(\d+)') { [int]$Matches[1] } })
    $rested = @($off | Select-Object -Index 0, 2, 3, 4, 5)
    Check ($off.Count -eq 6 -and -not ($rested | Where-Object { $_ -lt 1500 -or $_ -gt 2100 })) "and goes about 1.5 seconds after they rest ($($off -join ', ') ms)"
    Check ($off.Count -eq 6 -and $off[1] -lt 300) "a little scrolling up brings the bar back and the label goes at once ($($off[1]) ms)"
    Check ($on.Count -gt 0 -and $twice -eq 0) "the label never shows together with the bar's own number ($twice frames)"
    $idle = @(Lines $run 'pdf-label-idle *')
    Check ($idle.Count -eq 1 -and $idle[0] -match 'paints=(\d+)$' -and [int]$Matches[1] -le 2) "nothing draws again once it has gone ($idle)"
}

# 16. A PDF with one page needs no label.
$steps = @(
    Wait 'pdf-ready'; foreach ($k in 1..10) { Key 'ctrl-=' }
    foreach ($k in 1..6) { $down.Clone() }; Pause 600
)
$run = Invoke-Flumen (Join-Path $Data 'short') (Save-Replay 'one-page' $steps)
$view = @(Lines $run 'pdf-view space="short" *')
Check ((Ran $run $steps) -and $view.Count -eq 1 -and $view[0] -notlike '* scroll=0 *' -and @(Lines $run 'pdf-label *').Count -eq 0) "a PDF with one page scrolls down without a label ($($view -join '; '))"

if ($script:failures -gt 0) { "check-pdfs failed: $script:failures of $($script:passes + $script:failures) checks. Data in $Data"; exit 1 }
"check-pdfs passed: $script:passes checks"
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
