# The smoke check of PDFs, in the running app, about ten steps on the main
# path: a generated 12-page PDF opened linked, as a drop does, and a second
# one kept as a copy; scroll, zoom, and fit to width; a line selected with
# the mouse and copied; Ctrl+F finding a word on page 3; Ctrl+K finding the
# PDF by that word; a tag and a star from its row's menu; Settings' Storage
# listing the kept copy. Then the linked file moves, and Locate finds it
# again with its tag and star; the kept PDF goes to the Trash and is deleted
# for good, which removes its copy; and a restart finds the same notes.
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
    # The notes bar starts folded since M19a. These replays click its rows, so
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
    Wait 'note-name'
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

if ($script:failures -gt 0) { "check-pdfs failed: $script:failures of $($script:passes + $script:failures) checks. Data in $Data"; exit 1 }
"check-pdfs passed: $script:passes checks"
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
