# Proves reviewing a Space's cards in the running app: a seeded Space of
# ten cards reviewed from start to finish, flipping by Space, Enter, and a
# click and grading by 1, 2, Enter, and the buttons, three cards graded
# Again coming back after the rest, the end screen's totals, Review again
# starting a new shuffle by Enter and by its button, Close, and nothing
# written. Then the keys while the review is open: Ctrl+Z, Ctrl+D, and
# typing reach no editor, Esc gives the keys back to the editor, and
# leaving the page ends the review. `+ Tag` opened and closed under the
# review gives the keys back to the review, and a held Enter acts once.
# Then a canvas Space: no Study button
# while it holds no card, and a card typed into a box with `?? ` reviewed.
#   pwsh -File scripts/check-review.ps1
# It sends no input through Windows and never takes the foreground. Every
# launch passes --no-activate and --no-companion and drives the window with
# --replay, whose click and wait steps name probes the page paints, and
# --report-focus, whose review lines the checks read. The replays never
# know the shuffle: they grade by position, and the checks read which card
# each step showed from the report.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-review')
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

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

function Unquote([string]$s) { $s -replace '\\"', '"' -replace '\\\\', '\' }
$q = '"((?:[^"\\]|\\.)*)"'

# Each review line as the report printed it.
function Read-Report([string[]]$lines) {
    $reviews = [Collections.Generic.List[object]]::new()
    foreach ($line in $lines) {
        if ($line -match "^review snapshot=\d+ space=$q cards=(\d+) state=(\w+) question=(-|$q) left=(\d+) again=(\d+) total=(\d+) unix-ms=\d+$") {
            $reviews.Add([pscustomobject]@{
                    Space = Unquote $Matches[1]; Cards = [int]$Matches[2]; State = $Matches[3]
                    Question = if ($Matches[4] -eq '-') { $null } else { Unquote $Matches[5] }
                    Left = [int]$Matches[6]; Again = [int]$Matches[7]; Total = [int]$Matches[8]
                })
        } elseif ($line -like 'review *') {
            throw "a report line the check can't read: $line"
        }
    }
    [pscustomobject]@{ Reviews = $reviews.ToArray(); Steps = @($lines | Where-Object { $_ -like 'replay step=*' }) }
}
function Show-Review($r) {
    if ($r.State -in 'question', 'answer') { "$($r.State) [$($r.Question)] left=$($r.Left) again=$($r.Again) total=$($r.Total)" }
    else { "$($r.State) cards=$($r.Cards) again=$($r.Again) total=$($r.Total)" }
}

function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 120, [int]$quitAfter = 300) {
    $t = 0
    $timed = foreach ($s in $steps) { $s.at = $t; $t += $gap; $s }
    $timed = @($timed) + @{ at = $t - $gap + $quitAfter; quit = $true }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
    $path
}

function Invoke-Flumen([string]$dir, [string]$replay) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    # The notes bar starts folded since M19a. These replays click its rows, so
    # each launch starts as someone who left it open, keeping the saved tabs.
    $barFile = Join-Path $dir 'tabs.json'
    & { New-Item -ItemType Directory -Force $dir | Out-Null
        $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
        $saved['notes_bar'] = $true
        [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-focus')) { $psi.ArgumentList.Add($a) }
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
    if ($p.ExitCode -ne 0 -or $stderr.Result.Trim()) { throw "flumen exited $($p.ExitCode) after ${replay}: $($stderr.Result)" }
    Read-Report @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

function Get-Dump([string]$dir) {
    $dump = & "$examples\dump.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    @($dump)
}
function Seed([string]$name, [string[]]$seedArgs) {
    $dir = Join-Path $Data $name
    & "$examples\seed.exe" $dir @seedArgs | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "seed $seedArgs failed" }
    $dir
}

function Click([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Repeat([string]$key) { @{ repeat = $key } }
function Ran($run, [object[]]$steps) { $run.Steps.Count -eq @($steps).Count + 1 }

# The questions each pass of a review showed, in the order they came up.
# A pass runs from a review's first card to its end screen.
function Read-Passes($reviews) {
    $found = [Collections.Generic.List[object]]::new()
    $current = $null
    foreach ($r in $reviews) {
        if ($r.State -eq 'question') {
            if ($null -eq $current) { $current = [Collections.Generic.List[string]]::new() }
            $current.Add($r.Question)
        } elseif ($r.State -in 'done', 'closed' -and $null -ne $current) {
            $found.Add([pscustomobject]@{ Questions = $current.ToArray(); End = $r })
            $current = $null
        }
    }
    $found.ToArray()
}

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null

$deck = Seed 'deck' @('--cards', '10')
$keysData = Join-Path $Data 'keys'
Copy-Item -Recurse $deck $keysData
$all = 1..10 | ForEach-Object { "Question $_" }

# Ten cards, thirteen grades: Again on the 2nd, 5th, and 8th card shown.
# Flips cycle Space, Enter, a click on the card; grades cycle 3 (Good), Enter, a
# click on Got it, and Again is 1 or a click on Again.
$flips = @((Key 'space'), (Key 'enter'), (Click 'review-card'))
$gotIts = @((Key '3'), (Key 'enter'), (Click 'review-got-it'))
$agains = @{ 2 = (Key '1'); 5 = (Click 'review-again'); 8 = (Key '1') }
$steps = @((Wait 'space-review'), (Click 'space-review'), (Wait 'review-card'))
for ($i = 1; $i -le 13; $i++) {
    $steps += $flips[($i - 1) % 3].Clone()
    $steps += Wait 'review-got-it'
    $steps += if ($agains.ContainsKey($i)) { $agains[$i].Clone() } else { $gotIts[($i - 1) % 3].Clone() }
}
$steps += Wait 'review-restart'; $steps += Key 'enter'; $steps += Wait 'review-card'
for ($i = 1; $i -le 10; $i++) { $steps += Key 'space'; $steps += Wait 'review-got-it'; $steps += Key '3' }
$steps += Wait 'review-restart'; $steps += Click 'review-restart'; $steps += Wait 'review-card'
for ($i = 1; $i -le 10; $i++) { $steps += Key 'enter'; $steps += Wait 'review-got-it'; $steps += Key 'enter' }
$steps += Wait 'review-restart'; $steps += Click 'review-close'

$before = Get-Dump $deck
$run = Invoke-Flumen $deck (Save-Replay 'deck' $steps)
$after = Get-Dump $deck
Check (Ran $run $steps) "the review replay ran all its steps and quit ($($run.Steps.Count) step lines)"
"  Review, change by change:"; $run.Reviews | ForEach-Object { "    $(Show-Review $_)" }
$rounds = @(Read-Passes $run.Reviews)
Check ($rounds.Count -eq 3) "three reviews ran to their end screens ($($rounds.Count))"
$first = $run.Reviews | Where-Object State -eq 'question' | Select-Object -First 1
Check ($run.Reviews[0].State -eq 'closed' -and $run.Reviews[0].Cards -eq 10) "the open Space shows a Study button for 10 cards ($(Show-Review $run.Reviews[0]))"
Check ($first -and $first.Left -eq 10 -and $first.Again -eq 0 -and $first.Total -eq 10) "the review starts with 10 left ($(Show-Review $first))"

$one = $rounds[0].Questions
$firstPass = @($one | Select-Object -First 10)
Check ($one.Count -eq 13) "the first review showed 13 cards for 10 cards and 3 Agains ($($one.Count))"
Check ((@($firstPass | Sort-Object -Unique).Count -eq 10) -and -not (Compare-Object $firstPass $all)) "its first ten are the ten cards, each once ($($firstPass -join ', '))"
$back = @($one | Select-Object -Skip 10)
$wanted = @($one[1], $one[4], $one[7])
Check (($back -join '|') -ceq ($wanted -join '|')) "the three cards graded Again come back after the rest, in the order they were graded ($($back -join ', '); expected $($wanted -join ', '))"
$flipped = 0
for ($k = 0; $k -lt $run.Reviews.Count - 1; $k++) {
    $r = $run.Reviews[$k]; $n = $run.Reviews[$k + 1]
    if ($r.State -eq 'question' -and $n.State -eq 'answer' -and $n.Question -ceq $r.Question) { $flipped++ }
}
Check ($flipped -eq 33) "every card shown flipped to its answer before its grade: Space, Enter, and a click on the card ($flipped of 33)"
$eleventh = @($run.Reviews | Where-Object State -eq 'question')[10]
# Again counts the cards waiting besides the one showing.
Check ($eleventh.Left -eq 3 -and $eleventh.Again -eq 2 -and $eleventh.Total -eq 10) "after the first pass 3 are left: the first Again card shows and 2 more wait ($(Show-Review $eleventh))"
$end = $rounds[0].End
Check ($end.State -eq 'done' -and $end.Total -eq 10 -and $end.Again -eq 3) "the end screen says 10 cards, 3 needed Again ($(Show-Review $end))"

$two = $rounds[1].Questions; $three = $rounds[2].Questions
Check ($two.Count -eq 10 -and -not (Compare-Object $two $all) -and $rounds[1].End.Total -eq 10 -and $rounds[1].End.Again -eq 0) "Enter on the end screen reviews again, all ten Got it ($($two -join ', '))"
Check ($three.Count -eq 10 -and -not (Compare-Object $three $all) -and $rounds[2].End.Total -eq 10) "Review again does the same ($($three -join ', '))"
Check ((($two -join '|') -cne ($firstPass -join '|')) -or (($three -join '|') -cne ($firstPass -join '|'))) 'a review again is a new shuffle: its order differs from the first'
Check ($run.Reviews[-1].State -eq 'closed') "Close ends the review ($(Show-Review $run.Reviews[-1]))"
Check (($after -join "`n") -ceq ($before -join "`n")) "nothing was written: the dump before and after the reviews is the same ($($before.Count) and $($after.Count) lines)"

# The keys while the review is open. Typed text lands at the caret, so
# what reaches the editor shows as `abc` and `z` side by side. A drag after
# Esc draws a stroke only if Ctrl+D reached the editor, as the control run
# with Ctrl+D sent to the editor shows.
$drag = @(@{ down = @{ x = 400; y = 200 } }, @{ move = @{ x = 460; y = 220 } }, @{ up = @{ x = 520; y = 240 } })
$drawData = Join-Path $Data 'draw'
Copy-Item -Recurse $deck $drawData
$steps = @((Wait 'space-review'), (Key 'ctrl-d')) + $drag
$run = Invoke-Flumen $drawData (Save-Replay 'draw' $steps)
$strokes = @(Get-Dump $drawData | Where-Object { $_ -clike 'stroke *' })
Check ((Ran $run $steps) -and $strokes.Count -eq 1) "with the editor holding the keys, Ctrl+D and a drag draw a stroke ($($strokes -join '; '))"

$steps = @(
    (Wait 'space-review'), (Text 'abc'), (Click 'space-review'), (Wait 'review-card')
    (Key 'ctrl-z'), (Key 'ctrl-d'), (Text 'x'), (Key 'escape')
    (Text 'z')
) + $drag + @(
    (Click 'space-review'), (Wait 'review-card'), (Key 'space'), (Wait 'review-got-it')
    (Key 'ctrl-4'), (Wait 'tasks-add'), (Click 'tab' 0), (Wait 'space-review')
)
$before = Get-Dump $keysData
$run = Invoke-Flumen $keysData (Save-Replay 'keys' $steps)
$after = Get-Dump $keysData
Check (Ran $run $steps) "the keys replay ran all its steps and quit ($($run.Steps.Count) step lines)"
"  Review, change by change:"; $run.Reviews | ForEach-Object { "    $(Show-Review $_)" }
$states = @($run.Reviews | ForEach-Object State) -join ','
Check ($states -ceq 'closed,question,closed,question,answer,closed') "Esc closes the review, and going to Tasks and back ends the second ($states)"
$typed = @($after | Where-Object { $_ -clike '*abcz*' })
Check ($typed.Count -eq 1 -and (($after -join "`n").Replace('abcz', '') -ceq ($before -join "`n"))) "Ctrl+Z, Ctrl+D, and typing reach no editor while the review is open, and after Esc the editor types again and a drag draws nothing: the only change is abcz ($($typed -join '; '))"

# Closing a header popover gives the keys back to the review, not to the
# editor under it: Space and 1 after the task picker and Esc flip
# and grade.
$tagData = Join-Path $Data 'tag'
Copy-Item -Recurse $deck $tagData
$steps = @(
    (Wait 'space-review'), (Click 'space-review'), (Wait 'review-card')
    (Click 'note-more'), (Wait 'note-menu-link'), (Click 'note-menu-link'), (Wait 'link-picker-field'), (Key 'escape')
    (Key 'space'), (Key '1')
)
$before = Get-Dump $tagData
$run = Invoke-Flumen $tagData (Save-Replay 'tag' $steps)
$after = Get-Dump $tagData
"  Review, change by change:"; $run.Reviews | ForEach-Object { "    $(Show-Review $_)" }
$states = @($run.Reviews | ForEach-Object State) -join ','
$graded = $run.Reviews[-1]
Check ((Ran $run $steps) -and $states -ceq 'closed,question,answer,question' -and $graded.Again -eq 1 -and $graded.Left -eq 10) "after + Tag and Esc, Space shows the answer and 1 grades it Again ($states; $(Show-Review $graded))"
Check (($after -join "`n") -ceq ($before -join "`n")) "neither key reached the editor: the dump is unchanged ($($before.Count) and $($after.Count) lines)"

# A held Enter repeats, and a repeat does nothing in the review: the first
# press shows the answer, and the repeats neither grade it nor go on.
$heldData = Join-Path $Data 'held'
Copy-Item -Recurse $deck $heldData
$steps = @(
    (Wait 'space-review'), (Click 'space-review'), (Wait 'review-card')
    (Key 'enter'), (Repeat 'enter'), (Repeat 'enter'), (Repeat 'enter'), (Repeat '2'), (Repeat '1')
)
$run = Invoke-Flumen $heldData (Save-Replay 'held' $steps)
"  Review, change by change:"; $run.Reviews | ForEach-Object { "    $(Show-Review $_)" }
$states = @($run.Reviews | ForEach-Object State) -join ','
Check ((Ran $run $steps) -and $states -ceq 'closed,question,answer' -and $run.Reviews[-1].Left -eq 10) "a held Enter shows the answer once, and its repeats and repeated 2 and 1 do nothing ($states; $(Show-Review $run.Reviews[-1]))"

# A canvas with no card shows no Study button. A card typed into a new box
# with `?? ` shows one and reviews.
$canvas = Seed 'canvas' @('--canvas', '0')
$steps = @(
    @{ down = @{ x = 300; y = 200 } }, @{ up = @{ x = 300; y = 200 } }
    (Text '?? Two plus two'), (Key 'enter'), (Text 'Four')
    (Wait 'space-review'), (Click 'space-review'), (Wait 'review-card'), (Key 'space'), (Wait 'review-got-it'), (Key '3')
    (Wait 'review-restart'), (Key 'escape')
)
$run = Invoke-Flumen $canvas (Save-Replay 'canvas' $steps)
Check (Ran $run $steps) "the canvas replay ran all its steps and quit ($($run.Steps.Count) step lines)"
"  Review, change by change:"; $run.Reviews | ForEach-Object { "    $(Show-Review $_)" }
Check ($run.Reviews[0].Cards -eq 0 -and $run.Reviews[0].State -eq 'closed') "a Space with no card shows no Study button ($(Show-Review $run.Reviews[0]))"
$asked = $run.Reviews | Where-Object State -eq 'question' | Select-Object -First 1
$answered = $run.Reviews | Where-Object State -eq 'answer' | Select-Object -First 1
$done = $run.Reviews | Where-Object State -eq 'done' | Select-Object -First 1
Check ($asked -and $asked.Question -ceq 'Two plus two' -and $asked.Cards -eq 1 -and $answered) "the card typed into a box with ?? reviews: its question shows, then its answer ($(Show-Review $asked))"
Check ($done -and $done.Total -eq 1 -and $done.Again -eq 0 -and $run.Reviews[-1].State -eq 'closed') "Got it ends it with 1 card, and Esc closes the end screen ($(Show-Review $done))"
Check (@(Get-Dump $canvas | Where-Object { $_ -clike '*card*Two plus two*' }).Count -eq 1) 'the dump holds the card'

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
if ($script:failures -gt 0) { "check-review failed: $script:failures of $($script:passes + $script:failures) checks"; exit 1 }
"check-review passed: $script:passes checks"
