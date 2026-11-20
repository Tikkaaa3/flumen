# Smoke check of card faces in the running app: writing cards on a note page,
# the face that shows once the caret leaves, a click that flips it and a second
# that flips it back, a double-click and Enter that write in it again, Space
# on a picked card, typing on a face changing nothing, a flip adding no undo
# step, Study with every card, a card face in a box on a note space, and a
# restart showing every card's question again.
#   pwsh -File scripts/check-card-faces.ps1
# It sends no input through Windows and never takes the foreground. Every
# launch passes --no-activate and --no-companion and drives the window with
# --replay. The checks read --report-pages, whose card-face lines come from
# the frame the editor paints, --report-focus for the review, and the dump of
# the database for the text.
param(
    [string]$Exe = 'target\release\focus.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'focus-check-card-faces')
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Set-Location (Split-Path $PSScriptRoot -Parent)

cargo build --release -q -p focus -p focus-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$utf8 = [Text.UTF8Encoding]::new($false)

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}

function Get-Blocks([string]$dir, [string]$title) {
    $dump = & "$examples\dump.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    $in = $false
    foreach ($line in $dump) {
        if ($line -like 'space *') { $in = $line -like "space `"$title`"*"; continue }
        if ($in -and $line -match '^(card|p|box) ') { $line }
    }
}

# Each snapshot of the faces, as one string per face, and the review lines.
function Read-Report([string[]]$lines) {
    $faces = [Collections.Generic.List[object]]::new()
    $pieces = [Collections.Generic.List[string]]::new()
    foreach ($line in $lines) {
        if ($line -match '^faces snapshot=\d+ count=\d+$') {
            $faces.Add([Collections.Generic.List[string]]::new())
        } elseif ($line -match '^card-face (.*)$') {
            $faces[$faces.Count - 1].Add($Matches[1])
        } elseif ($line -match '^card-piece (.*)$') {
            $pieces.Add($Matches[1])
        }
    }
    [pscustomobject]@{
        Faces = $faces.ToArray()
        Pieces = $pieces.ToArray()
        Reviews = @($lines | Where-Object { $_ -like 'review snapshot=*' })
        Steps = @($lines | Where-Object { $_ -like 'replay step=*' })
    }
}

function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 120, [int]$quitAfter = 700) {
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

function Invoke-Focus([string]$dir, [string]$replay) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    # The notes bar starts folded since M19a. These replays click its rows, so
    # each launch starts as someone who left it open, keeping the saved tabs.
    $barFile = Join-Path $dir 'tabs.json'
    & { New-Item -ItemType Directory -Force $dir | Out-Null
        $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
        $saved['notes_bar'] = $true
        [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-pages', '--report-focus')) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(120000)) { throw "focus did not quit after $replay" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($p.ExitCode -ne 0 -or $stderr.Result.Trim()) { throw "focus exited $($p.ExitCode) after ${replay}: $($stderr.Result)" }
    Read-Report @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

function Click([string]$probe) { @{ click = $probe; nth = 0; clicks = 1 } }
function Wait([string]$probe) { @{ wait = $probe; nth = 0 } }
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Pause([int]$ms) { @{ pause = $ms } }
# A press and release at a point on the first sheet, in page units.
function Tap([double]$x, [double]$y, [int]$clicks = 1) {
    @{ down = @{ page = 1; x = $x; y = $y }; clicks = $clicks }
    @{ up = @{ page = 1; x = $x; y = $y } }
}
# A press and release at a point of the view, for a note space.
function TapView([double]$x, [double]$y, [int]$clicks = 1) {
    @{ down = @{ x = $x; y = $y }; clicks = $clicks }
    @{ up = @{ x = $x; y = $y } }
}
function Ran($run, $steps) { $run.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1 }
function Has($faces, [string]$pattern) { @($faces | Where-Object { $_ -match $pattern }).Count -gt 0 }

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$dir = Join-Path $Data 'faces'

# 1. Write two cards and leave them.
$write = @(
    Click 'notes-new'; Wait 'new-pages'; Click 'new-pages'; Wait 'note-name'
    Key 'f2'; Text 'Deck'; Pause 300; Key 'enter'; Pause 300
    Text '?? What is WAL?'; Key 'enter'; Text 'Write-ahead log'; Key 'enter'; Key 'enter'
    Text '?? No answer yet here'; Key 'enter'; Key 'enter'; Text 'After the cards'; Pause 600
)
$first = Invoke-Focus $dir (Save-Replay 'write' $write)
Check (Ran $first $write) "the writing replay ran all its steps ($($first.Steps.Count) step lines)"
$expected = @(
    'card [] "What is WAL?\nWrite-ahead log"'
    'card [] "No answer yet here"'
    'p [] "After the cards"'
)
$blocks = @(Get-Blocks $dir 'Deck')
Check (($blocks -join "`n") -ceq ($expected -join "`n")) "the two cards and the paragraph are stored as typed ($($blocks -join ' | '))"
$shown = $first.Faces[-1]
Check ((Has $shown '^block=0 page=1 rows=0\.\.3 side=question blank=false picked=false$') -and (Has $shown '^block=1 page=1 rows=0\.\.3 side=question blank=false picked=false$')) "once the caret leaves, both cards show their question as a face ($($shown -join ' / '))"
Check (@($first.Pieces | Where-Object { $_ -like 'block=0 *divider=true*' }).Count -ge 1) 'while it was written the card showed its editable form'

# 2. Click to flip, click again to flip back, and the card with no answer.
$flip = @(
    Pause 800
    Tap 300 156; Pause 400
    Tap 300 156; Pause 400
    Tap 300 276; Pause 400
)
$run = Invoke-Focus $dir (Save-Replay 'flip' $flip)
Check (Ran $run $flip) "the flip replay ran all its steps ($($run.Steps.Count) step lines)"
$seen = @($run.Faces | ForEach-Object { $_ -join ' / ' })
Check (@($seen | Where-Object { $_ -match 'block=0 page=1 rows=0\.\.3 side=answer blank=false picked=true' }).Count -ge 1) 'a click flips the card to its answer and picks it'
Check (Has $run.Faces[-1] '^block=0 page=1 rows=0\.\.3 side=question') 'a second click flips it back to its question'
Check (Has $run.Faces[-1] '^block=1 page=1 rows=0\.\.3 side=answer blank=true picked=true$') "a card with no answer yet flips to its empty answer side ($($run.Faces[-1] -join ' / '))"
Check ((@(Get-Blocks $dir 'Deck') -join "`n") -ceq ($expected -join "`n")) 'flipping wrote nothing to the note'

# 3. The keys on a picked card: Space flips, typing does nothing, Enter writes
# in it, and Esc goes back to its face. A double-click also writes in it.
$keys = @(
    Pause 800
    Tap 300 156; Pause 300; Tap 300 156; Pause 300
    Key 'space'; Pause 300
    Text 'typed on a face'; Key 'backspace'; Pause 300
    Key 'space'; Pause 300
    Key 'enter'; Pause 300; Text ' Really?'; Pause 300
    Key 'escape'; Pause 300
    Tap 300 276 2; Pause 300; Text 'Sure'; Pause 300; Key 'escape'; Pause 300
)
$run = Invoke-Focus $dir (Save-Replay 'keys' $keys)
Check (Ran $run $keys) "the keys replay ran all its steps ($($run.Steps.Count) step lines)"
$seen = @($run.Faces | ForEach-Object { $_ -join ' / ' })
Check (@($seen | Where-Object { $_ -match 'block=0 page=1 rows=0\.\.3 side=answer blank=false picked=true' }).Count -ge 1) 'Space flips a picked card'
$after = @(
    'card [] "What is WAL? Really?\nWrite-ahead log"'
    'card [] "No answer yet hereSure"'
    'p [] "After the cards"'
)
$blocks = @(Get-Blocks $dir 'Deck')
Check (($blocks -join "`n") -ceq ($after -join "`n")) "typing on a face changed nothing, and Enter and a double-click wrote in the cards ($($blocks -join ' | '))"
Check (Has $run.Faces[-1] '^block=0 page=1 rows=0\.\.3 side=question') 'Esc showed the face again after writing'

# 4. A flip adds no undo step: write, flip, then undo takes back the writing.
$undo = @(
    Pause 800
    Tap 300 276 2; Pause 300; Text 'X'; Pause 300; Key 'escape'; Pause 300
    Tap 300 276; Pause 300; Key 'ctrl-z'; Pause 500
)
$run = Invoke-Focus $dir (Save-Replay 'undo' $undo)
Check (Ran $run $undo) "the undo replay ran all its steps ($($run.Steps.Count) step lines)"
$blocks = @(Get-Blocks $dir 'Deck')
Check ($blocks[1] -ceq 'card [] "No answer yet hereSure"') "after a flip, undo takes back the last writing and not the flip ($($blocks[1]))"

# 5. Study reviews every card in the note.
$study = @(
    Pause 800
    Wait 'space-review'; Click 'space-review'; Wait 'review-card'; Pause 300
    Key 'escape'; Pause 300
)
$run = Invoke-Focus $dir (Save-Replay 'study' $study)
Check (Ran $run $study) "the study replay ran all its steps ($($run.Steps.Count) step lines)"
Check (@($run.Reviews | Where-Object { $_ -match 'space="Deck" cards=2 state=question .* left=2 ' }).Count -ge 1) "Study starts a review of both cards ($($run.Reviews[-1]))"

# 6. A card alone in a box on a note space shows its face and flips.
$canvas = @(
    Click 'notes-new'; Wait 'new-canvas'; Click 'new-canvas'; Wait 'note-name'
    Key 'f2'; Text 'Board'; Pause 300; Key 'enter'; Pause 300
    @{ down = @{ x = 200; y = 160 }; clicks = 1 }; @{ up = @{ x = 200; y = 160 } }
    Text '?? Canvas question'; Key 'enter'; Text 'Canvas answer'; Pause 300
    Key 'escape'; Pause 200; Key 'escape'; Pause 500
    TapView 260 175; Pause 400
)
$run = Invoke-Focus $dir (Save-Replay 'canvas' $canvas)
Check (Ran $run $canvas) "the note space replay ran all its steps ($($run.Steps.Count) step lines)"
$board = @(Get-Blocks $dir 'Board')
Check ($board.Count -eq 2 -and $board[1] -ceq 'card [] "Canvas question\nCanvas answer"') "the card on the note space is stored in its box ($($board -join ' | '))"
$seen = @($run.Faces | ForEach-Object { $_ -join ' / ' })
Check (@($seen | Where-Object { $_ -match 'block=0 page=1 rows=0\.\.3 side=question' }).Count -ge 1) 'a card in a box shows its face'
Check (Has $run.Faces[-1] '^block=0 page=1 rows=0\.\.3 side=answer blank=false picked=true$') "a click flips the card in its box ($($run.Faces[-1] -join ' / '))"

# The same box from the keyboard: Tab picks it, Space flips it, Enter writes.
$boxKeys = @(
    Pause 1000
    Key 'tab'; Pause 300
    Key 'space'; Pause 400
    Key 'enter'; Pause 300; Text ' more'; Pause 300
    Key 'escape'; Pause 200; Key 'escape'; Pause 400
)
$run = Invoke-Focus $dir (Save-Replay 'box-keys' $boxKeys)
Check (Ran $run $boxKeys) "the box keys replay ran all its steps ($($run.Steps.Count) step lines)"
$seen = @($run.Faces | ForEach-Object { $_ -join ' / ' })
Check (@($seen | Where-Object { $_ -match 'side=answer blank=false picked=true' }).Count -ge 1) "Space flips a card whose box Tab picked ($($seen -join ' ; '))"
$board = @(Get-Blocks $dir 'Board')
Check ($board[1] -ceq 'card [] "Canvas question\nCanvas answer more"') "Enter writes in a card whose box is picked ($($board[1]))"

# 7. A restart shows every card's question again, and the database is clean.
$reopen = @(Pause 1500)
$run = Invoke-Focus $dir (Save-Replay 'reopen' $reopen)
Check (Has $run.Faces[-1] 'side=question') "a restart shows the question side ($($run.Faces[-1] -join ' / '))"
Check (-not (Has $run.Faces[-1] 'side=answer')) 'no card stays flipped after the note closes'
$db = & "$examples\check_db.exe" $dir
Check ($db -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the database is clean ($db)"

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
if ($script:failures -gt 0) { "check-card-faces failed: $script:failures of $($script:passes + $script:failures) checks"; exit 1 }
"check-card-faces passed: $script:passes checks"
