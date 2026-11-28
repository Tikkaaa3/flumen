# Proves flashcards in the editor in the running app: `?? ` making a card
# on Pages, Enter moving from the question to the answer and Enter on an
# empty last answer line leaving the card, the Q and A letters, the
# Question and Answer placeholders and the divider, undo turning the
# shortcut back into text, a card taller than a whole page starting at the
# top of a page and cut only then, framed on each piece, open at the cut,
# with each letter on the piece that holds its row, a card typed into a box
# on a canvas, and a restart showing the same dump and each card's face.
#   pwsh -File scripts/check-cards.ps1 [-Shots <folder>]
# It sends no input through Windows and never takes the foreground. Every
# launch passes --no-activate and --no-companion and drives the window with
# --replay. The card checks read --report-pages, whose card-piece lines
# come from the same function the painter draws each piece's frame and
# letters with.
# With -Shots it also saves PrintWindow captures of cards on Pages in the
# light theme with an Answer placeholder and in the dark theme with a
# Question placeholder, of a card cut by a page break, and of a card on a
# canvas. Card pieces are reported on Pages only, so the canvas card's
# letters are seen in its capture.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-cards'),
    [string]$Shots,
    # The toolbar style to run in, dock or ribbon (--toolbar); the setting by default.
    [ValidateSet('', 'dock', 'ribbon')][string]$Toolbar = ''
)
$styleArgs = if ($Toolbar) { @('--toolbar', $Toolbar) } else { @() }

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Set-Location (Split-Path $PSScriptRoot -Parent)

cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$utf8 = [Text.UTF8Encoding]::new($false)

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

# Each snapshot of card pieces, as one string per piece.
function Read-Report([string[]]$lines) {
    $cards = [Collections.Generic.List[object]]::new()
    $faces = [Collections.Generic.List[object]]::new()
    foreach ($line in $lines) {
        if ($line -match '^cards snapshot=\d+ pieces=\d+$') {
            $cards.Add([Collections.Generic.List[string]]::new())
        } elseif ($line -match '^card-piece (.*)$') {
            $cards[$cards.Count - 1].Add($Matches[1])
        } elseif ($line -match '^faces snapshot=\d+ count=\d+$') {
            $faces.Add([Collections.Generic.List[string]]::new())
        } elseif ($line -match '^card-face (.*)$') {
            $faces[$faces.Count - 1].Add($Matches[1])
        }
    }
    [pscustomobject]@{
        Cards = $cards.ToArray()
        Faces = $faces.ToArray()
        Steps = @($lines | Where-Object { $_ -like 'replay step=*' })
    }
}

function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 120, [int]$quitAfter = 600) {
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

function Start-Flumen([string]$dir, [string]$replay, [string[]]$Extra = @()) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in $styleArgs) { $psi.ArgumentList.Add($a) }
    # The notes bar starts folded since M19a. These replays click its rows, so
    # each launch starts as someone who left it open, keeping the saved tabs.
    $barFile = Join-Path $dir 'tabs.json'
    & { New-Item -ItemType Directory -Force $dir | Out-Null
        $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
        $saved['notes_bar'] = $true
        [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay) + $Extra) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.UseShellExecute = $false
    [Diagnostics.Process]::Start($psi)
}

function Invoke-Flumen([string]$dir, [string]$replay) {
    $p = Start-Flumen $dir $replay @('--report-pages')
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(120000)) { throw "flumen did not quit after $replay" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($p.ExitCode -ne 0 -or $stderr.Result.Trim()) { throw "flumen exited $($p.ExitCode) after ${replay}: $($stderr.Result)" }
    Read-Report @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

function Click([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth; clicks = 1 } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Pause([int]$ms) { @{ pause = $ms } }
function Press([double]$x, [double]$y) { @{ down = @{ x = $x; y = $y }; clicks = 1 }; @{ up = @{ x = $x; y = $y } } }
function Ran($run, $steps) { $run.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1 }
function Space-Blocks($dump, [string]$title) {
    $in = $false
    foreach ($line in $dump) {
        if ($line -like 'space *') { $in = $line -like "space `"$title`"*"; continue }
        if ($in -and $line -match '^(card|p|box) ') { $line }
    }
}

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$dir = Join-Path $Data 'cards'

$long = (1..60 | ForEach-Object { "Line $_ of a question long enough to wrap onto rows of its own." }) -join ' '
$pages = @(
    Click 'notes-new'; Wait 'new-pages'; Click 'new-pages'; Wait 'note-name'
    Key 'f2'; Text 'Deck'; Pause 300; Key 'enter'; Pause 300
    Text '?? What is WAL?'; Key 'enter'; Text 'Write-ahead log'; Key 'enter'; Key 'enter'; Text 'After the card'
    Key 'enter'; Text '?? Second'; Key 'enter'; Pause 300; Key 'enter'
    Text '?? '; Pause 300; Key 'ctrl-z'; Pause 300
    Key 'end'; Key 'enter'; Text "?? $long"; Key 'enter'; Text 'Short answer'; Pause 600
)
$first = Invoke-Flumen $dir (Save-Replay 'pages' $pages)
Check (Ran $first $pages) "the Pages replay ran all its steps and quit ($($first.Steps.Count) step lines)"

$expected = @(
    'card [] "What is WAL?\nWrite-ahead log"'
    'p [] "After the card"'
    'card [] "Second"'
    'p [] "?? "'
    "card [] `"$long\nShort answer`""
)
$dump = Get-Dump $dir
$blocks = @(Space-Blocks $dump 'Deck')
Check (($blocks -join "`n") -ceq ($expected -join "`n")) "typing makes a card then a paragraph, Enter on an empty answer line leaves a card, and undo turns ?? back into text ($($blocks.Count) blocks: $(($blocks | ForEach-Object { $_.Substring(0, [Math]::Min(40, $_.Length)) }) -join ' | '))"

$seen = @($first.Cards | ForEach-Object { $_ })
Check ($seen -ccontains 'block=0 page=1 rows=0..2 top=edge bottom=edge divider=true placeholder=- letters=q,a') 'the WAL card is one framed piece with its divider over the answer, Q by the question and A by the answer'
Check ($seen -ccontains 'block=0 page=1 rows=0..1 top=edge bottom=edge divider=false placeholder=- letters=q') 'before the first Enter the card has no divider and no A'
Check (@($seen | Where-Object { $_ -cmatch '^block=2 page=1 rows=0..2 top=edge bottom=edge divider=true placeholder=answer letters=q,a$' }).Count -ge 1) 'an empty answer line under the divider shows the Answer placeholder beside its A'
Check (@($seen | Where-Object { $_ -cmatch '^block=3 page=1 rows=0..1 top=edge bottom=edge divider=false placeholder=question letters=q$' }).Count -ge 1) '?? on its own makes an empty card that shows the Question placeholder beside its Q'

$last = $first.Cards[-1]
$cut = @($last | Where-Object { $_ -like 'block=4 *' })
Check ($cut.Count -eq 2 -and $cut[0] -cmatch '^block=4 page=2 rows=0\.\.(\d+) top=edge bottom=cut divider=false placeholder=- letters=q$' -and $cut[1] -cmatch "^block=4 page=3 rows=$($Matches[1])\.\.\d+ top=cut bottom=edge divider=true placeholder=- letters=a$") "a card taller than a page starts at the top of one and a page break cuts it into two framed pieces, open at the cut, with Q on the first piece and the divider and A on the second, by the answer's first row ($($cut -join ' / '))"
Check ($last.Count -eq 2) "only the card being written draws its pieces, and the others show their faces ($($last.Count))"

$again = Invoke-Flumen $dir (Save-Replay 'reopen' @(Pause 1500))
Check ((Get-Dump $dir) -join "`n" -ceq ($dump -join "`n")) 'a restart shows the same dump'
$shown = if ($again.Faces.Count) { @($again.Faces[-1]) } else { @() }
Check (@($shown | Where-Object { $_ -match '^block=0 page=1 rows=0\.\.2 side=question ' }).Count -eq 1 -and @($shown | Where-Object { $_ -match '^block=2 page=1 rows=0\.\.2 side=question ' }).Count -eq 1 -and @($shown | Where-Object { $_ -match '^block=4 page=2 rows=0\.\.\d+ side=question ' }).Count -eq 1) "a restart shows every card's question, with its band, as a face ($($shown -join ' / '))"

Copy-Item -Recurse $dir (Join-Path $Data 'deck')
$canvas = @(
    Click 'notes-new'; Wait 'new-canvas'; Click 'new-canvas'; Wait 'note-name'
    Key 'f2'; Text 'Board'; Pause 300; Key 'enter'; Pause 300
    Press 200 160; Text '?? Canvas question'; Key 'enter'; Text 'Canvas answer'; Pause 300; Key 'escape'
)
$run = Invoke-Flumen $dir (Save-Replay 'canvas' $canvas)
Check (Ran $run $canvas) "the canvas replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$board = @(Space-Blocks (Get-Dump $dir) 'Board')
Check ($board.Count -eq 2 -and $board[0] -like 'box *' -and $board[1] -ceq 'card [] "Canvas question\nCanvas answer"') "a card typed on a canvas is in a box ($($board -join ' | '))"
$db = & "$examples\check_db.exe" $dir
Check ($db -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the database is clean ($db)"

if ($Shots) {
    . "$PSScriptRoot\win.ps1"
    New-Item -ItemType Directory -Force $Shots | Out-Null
    foreach ($shot in @(
            , @('pages-light', 'deck', @(Pause 300; Key 'ctrl-home'; Key 'down'; Key 'down'; Key 'end'; Key 'enter'; Text '?? Third'; Key 'enter'), @('--theme', 'light'))
            , @('pages-dark', 'deck', @(Pause 300; Key 'ctrl-home'; Key 'down'; Key 'down'; Key 'end'; Key 'enter'; Text '?? '), @('--theme', 'dark'))
            , @('page-break', 'deck', @(Pause 300; Key 'ctrl-end'; @{ wheel = -2 }), @('--theme', 'light'))
            , @('canvas', 'cards', @(Pause 300), @('--theme', 'light'))
        )) {
        $shotDir = Join-Path $Data "shot-$($shot[0])"
        Copy-Item -Recurse (Join-Path $Data $shot[1]) $shotDir
        $p = Start-Flumen $shotDir (Save-Replay "shot-$($shot[0])" $shot[2] -quitAfter 9000) $shot[3]
        try {
            $h = Wait-Window -ProcessId $p.Id
            Start-Sleep -Milliseconds 4000
            Save-WindowShot $h (Join-Path $Shots "cards-$($shot[0]).png")
        } finally {
            if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
        }
    }
    "screenshots: $Shots"
}

if ($script:failures -gt 0) { "check-cards failed: $script:failures of $($script:passes + $script:failures) checks"; exit 1 }
"check-cards passed: $script:passes checks"
