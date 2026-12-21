# Proves the Ctrl+K search in the running app, and measures how fast its
# results appear on 1,000 Spaces.
#   pwsh -File scripts/check-search.ps1 [-Shots <folder>]
# The hand-made cases: Ctrl+K from a note, from the Tasks page, and from the
# editor; typing narrows the rows; Up, Down, Enter, a click, and hover; Esc
# and Ctrl+K give the editor its caret back; a Pages hit puts the caret at
# the match with its block on screen; a canvas hit centres its box; a
# title hit; a task hit; the Inbox never shows; a trashed Space never shows; the
# empty box lists the recent Spaces; fast typing never shows a stale
# answer; Ctrl+K in the companion's windows does nothing; and #tags: the
# suggestions, narrowing them, Down, Tab and Enter completing one (quoted
# when it holds a space), a tag alone in recent order, a tag with a word,
# two tags, an unknown tag, the task a tag hides, Esc closing the
# suggestions before the search, a tag whose name holds a quote, Enter
# before an answer that opens nothing, a click on a suggestion, and a tag
# on more than 20 Spaces listing them all.
#
# The latency run types queries of 1, 2, 3, 4, and 5+ characters and of two
# words, a character at a time, and of one tag, two tags, and a tag with a
# word, on a generated library of 1,000 Spaces, and prints p50, p95, and
# max of search-latency-ms per class: from the keystroke reaching the field
# to the start of the frame after the one that drew its results. It fails
# only when a class's p95 is above $LatencyBound (see there).
#
# It sends no input through Windows and never takes the foreground. Every
# launch passes --no-activate and drives the window with --replay. All but
# one pass --no-companion: the companion case needs the icon and the popup,
# so it shows a real icon for about two seconds, as check-float does.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-search'),
    [string]$Shots
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

# --no-activate draws the window at about 30 frames a second, so a search
# whose reply takes 1 to 5 ms (search_latency on the same library) shows up
# here at one to two frame intervals, 35 to 70 ms. 400 ms is the point past
# which an answer no longer reads as following the keystroke. A check
# beside five other gates can lose a few frames, and stays far below it.
$LatencyBound = 400

cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$utf8 = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = $utf8
$lq = [char]0x201c; $rq = [char]0x201d

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}

function Unquote([string]$text) { $text -replace '\\"', '"' -replace '\\\\', '\' }
$q = '"((?:[^"\\]|\\.)*)"'

# Each report line this check reads, by kind, with the wall clock it
# carries, so checks across kinds can be put in order.
function Read-Report([string[]]$lines) {
    $searches = [Collections.Generic.List[object]]::new()
    $spaces = [Collections.Generic.List[object]]::new()
    $carets = [Collections.Generic.List[object]]::new()
    $tasks = [Collections.Generic.List[object]]::new()
    $pages = [Collections.Generic.List[object]]::new()
    $firsts = [Collections.Generic.List[int]]::new()
    $canvas = [Collections.Generic.List[object]]::new()
    $latency = [Collections.Generic.List[object]]::new()
    $recent = [Collections.Generic.List[string]]::new()
    foreach ($line in $lines) {
        if ($line -match "^search snapshot=\d+ open=(\w+) query=$q shows=(-|$q) selected=(\S+) rows=\d+ empty=(-|$q) tags=\d+ tag-selected=(\S+) unix-ms=(\d+)$") {
            $searches.Add([pscustomobject]@{
                    Open = $Matches[1] -eq 'true'; Query = Unquote $Matches[2]
                    Shows = if ($Matches[3] -eq '-') { $null } else { Unquote $Matches[4] }
                    Selected = $Matches[5]; Empty = if ($Matches[6] -eq '-') { '' } else { Unquote $Matches[7] }
                    TagSelected = $Matches[8]; At = [long]$Matches[9]
                    Rows = [Collections.Generic.List[object]]::new(); Tags = [Collections.Generic.List[object]]::new()
                })
        } elseif ($line -match "^search-tag ix=\d+ name=$q selected=(\w+)$") {
            $searches[$searches.Count - 1].Tags.Add([pscustomobject]@{ Name = Unquote $Matches[1]; Selected = $Matches[2] -eq 'true' })
        } elseif ($line -match "^search-row ix=\d+ kind=(\w+) id=(\S+) title=$q at=(\S+) snippet=(-|$q)$") {
            # Every list ends with Browse files and Open a folder, which
            # aren't hits, so the checks read the hits alone.
            if ($Matches[1] -in 'browse', 'folder', 'commands') { continue }
            $searches[$searches.Count - 1].Rows.Add([pscustomobject]@{
                    Kind = $Matches[1]; Id = $Matches[2]; Title = Unquote $Matches[3]; HitAt = $Matches[4]
                    Snippet = if ($Matches[5] -eq '-') { '' } else { Unquote $Matches[6] }
                })
        } elseif ($line -match "^space-tags snapshot=\d+ space=$q row=\w+ star=\w+ picker=\S+ focus=(\S+) tags=.* unix-ms=(\d+)$") {
            $spaces.Add([pscustomobject]@{ Space = Unquote $Matches[1]; Focus =$Matches[2]; At = [long]$Matches[3] })
        } elseif ($line -match "^space-lines snapshot=\d+ space=$q caret=(\S+) .* unix-ms=(\d+)$") {
            $carets.Add([pscustomobject]@{ Space = Unquote $Matches[1]; Caret = $Matches[2]; At = [long]$Matches[3] })
        } elseif ($line -match '^tasks snapshot=\d+ view=\w+ rows=\d+ done-group=\S+ undo=.* highlight=(\S+) unix-ms=(\d+)$') {
            $tasks.Add([pscustomobject]@{ Highlight = $Matches[1]; At = [long]$Matches[2]; Rows = [Collections.Generic.List[string]]::new() })
        } elseif ($line -match "^task-row ix=\d+ heading=\S+ title=$q ") {
            $tasks[$tasks.Count - 1].Rows.Add((Unquote $Matches[1]))
        } elseif ($line -match '^pages count=(\d+) zoom=\S+ caret-page=(\d+) view-page=(\d+) anchor=\S+ head=(\S+) ') {
            $pages.Add([pscustomobject]@{ Count = [int]$Matches[1]; CaretPage = [int]$Matches[2]; ViewPage = [int]$Matches[3]; Head = $Matches[4] })
        } elseif ($line -match '^pages-layout first-line=(-?\d+) ') {
            $firsts.Add([int]$Matches[1])
        } elseif ($line -match '^canvas snapshot=\d+ view=(\S+),(\S+) zoom=(\S+) size=(\S+),(\S+) ') {
            $canvas.Add([pscustomobject]@{ X = [double]$Matches[1]; Y = [double]$Matches[2]; Zoom = $Matches[3]; W = [double]$Matches[4]; H = [double]$Matches[5]; Boxes = @() })
        } elseif ($line -match '^canvas-box seq=\d+ id=\S+ origin=(\S+),(\S+) width=(\S+) height=(\S+) ') {
            $box = [pscustomobject]@{ X = [double]$Matches[1]; Y = [double]$Matches[2]; W = [double]$Matches[3]; H = [double]$Matches[4] }
            $canvas[$canvas.Count - 1].Boxes += $box
        } elseif ($line -match "^search-latency-ms query=$q ms=(\S+) reply-ms=(\S+) ") {
            $latency.Add([pscustomobject]@{ Query = Unquote $Matches[1]; Ms = [double]$Matches[2]; Reply = [double]$Matches[3] })
        }
    }
    [pscustomobject]@{
        Searches = $searches.ToArray(); Spaces = $spaces.ToArray(); Carets = $carets.ToArray(); Tasks = $tasks.ToArray()
        Pages = $pages.ToArray(); Firsts = $firsts.ToArray(); Canvas = $canvas.ToArray(); Latency = $latency.ToArray(); HomeRecent = $recent.ToArray()
        Steps = @($lines | Where-Object { $_ -like 'replay step=*' })
    }
}

function Show-Search($s) {
    if (-not $s) { return '(none)' }
    if (-not $s.Open) { return 'closed' }
    $rows = @($s.Rows | ForEach-Object { "$($_.Kind):$($_.Title)@$(if ($_.HitAt -like 'block:*') { 'block' } else { $_.HitAt })" })
    # With no hit, the selection stands on Browse files, which isn't one.
    $selected = if ($s.Rows.Count) { $s.Selected } else { '-' }
    $text = "query=[$($s.Query)] shows=[$($s.Shows)] selected=$selected rows=[$($rows -join ' | ')]"
    if ($s.Empty) { $text += " empty=[$($s.Empty)]" }
    # A suggestion Enter would take is starred.
    if ($s.Tags.Count) { $text += " tags=[$((@($s.Tags | ForEach-Object { "$($_.Name)$(if ($_.Selected) { '*' })" })) -join ' | ')]" }
    $text
}
function Has-Search($run, [string]$want) { @($run.Searches | Where-Object { (Show-Search $_) -ceq $want }).Count -gt 0 }
function Find-Search($run, [string]$want) { @($run.Searches | Where-Object { (Show-Search $_) -ceq $want })[0] }
function Last-Open($run) { @($run.Searches | Where-Object Open)[-1] }
# The first snapshot of a kind drawn at or after `$at`.
function After($list, [long]$at) { @($list | Where-Object { $_.At -ge $at })[0] }

function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 120, [int]$quitAfter = 400) {
    $t = 0
    $timed = foreach ($step in $steps) {
        if ($step.Contains('pause')) { $t += $step.pause; continue }
        if ($step.Contains('together')) { $t -= $gap; continue }
        $step.at = $t; $t += $gap; $step
    }
    if ($quitAfter -ge 0) { $timed = @($timed) + @{ at = $t - $gap + $quitAfter; quit = $true } }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
    $path
}

function Start-Flumen([string]$dir, [string]$replay, [string[]]$Extra = @(), [switch]$Companion) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    # The notes bar starts folded since M19a. These replays click its rows, so
    # each launch starts as someone who left it open, keeping the saved tabs.
    $barFile = Join-Path $dir 'tabs.json'
    & { New-Item -ItemType Directory -Force $dir | Out-Null
        $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
        $saved['notes_bar'] = $true
        [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
    $launch = @('--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-focus') + $Extra
    if (-not $Companion) { $launch = @('--no-companion') + $launch }
    foreach ($a in $launch) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.UseShellExecute = $false
    [Diagnostics.Process]::Start($psi)
}

# Launches with a replay that ends in quit and returns the parsed report.
function Invoke-Flumen([string]$dir, [string]$replay, [string[]]$Extra = @(), [switch]$Companion) {
    $p = Start-Flumen $dir $replay $Extra -Companion:$Companion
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

function New-Data([string]$name, [string]$from) {
    $dir = Join-Path $Data $name
    if ($from) { Copy-Item -Recurse (Join-Path $Data $from) $dir } else { New-Item -ItemType Directory -Force $dir | Out-Null }
    $dir
}

function Click([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Hover([string]$probe, [int]$nth = 0) { @{ hover = $probe; nth = $nth } }
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Pause([int]$ms) { @{ pause = $ms } }
# The next step runs in the same turn as the one before, with no frame or
# search reply between them.
function Together { @{ together = $true } }
# Waits until the list answers `$text`, which the field must hold: the
# search-answer probe paints, numbered by the field's length, once the
# answer to what the field holds is drawn.
function WaitAnswer([string]$text) { Wait 'search-answer' $text.Length }
function Ran($run, [object[]]$steps) { $run.Steps.Count -eq @($steps | Where-Object { -not ($_.Contains('pause') -or $_.Contains('together')) }).Count + 1 }
# Opens the search and types `$text` a character at a time, each answer
# given time to show before the next character.
function Search([string]$text) { (Key 'ctrl-k'); (Wait 'search-field'); foreach ($c in $text.ToCharArray()) { (Text "$c"); (Pause 150) } }
# Home is gone in 2.0: a run starts on the note it opens on.
function ToHome { (Wait 'rail') }
# Tags the open note from its menu, whose picker stands at its row in the
# notes bar. The picker's tag-picker-typed probe paints with how many
# characters its field holds, so Enter waits for it.
function Add-Tags([string[]]$names) { (Click 'note-more'); (Wait 'note-menu-tags'); (Click 'note-menu-tags'); (Wait 'tag-picker-field'); foreach ($n in $names) { (Text $n); (Wait 'tag-picker-typed' $n.Length); (Key 'enter') }; (Key 'escape'); (Pause 200) }
# The notes bar shows beside every page. Its tree lists the notes at the top
# level newest first, as the flat list did, so a row's place is the same.
function ToList { (Wait 'notes-bar') }
# Makes a note from the bar's + and names it in the field at its top, then
# Enter gives the editor the keys.
function New-Note([string]$kind, [string]$name) { (Click 'notes-new'); (Wait $kind); (Click $kind); (Wait 'note-name'); (Key 'f2'); (Text $name); (Key 'enter'); (Pause 300) }

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null

# The hand-made library: a three-page document with two lines added at its
# end, a canvas with one box viewed from far away, a titled Pages Space, a
# trashed one, and a task. The document and the
# titled Space carry Work, which the trashed one carried too, the titled
# Space also Deep work, and the canvas Travel.
$made = New-Data 'made'
& "$examples\seed.exe" $made --document 3 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed failed' }
$steps = @(
    ToHome; ToList; Click 'tree-note' 0; Pause 1500
    Key 'ctrl-end'; Key 'enter'; Text 'Remember the Zanzibar trip'; Key 'enter'; Text 'Lunch at the Café Mürren'; Pause 300; Key 'ctrl-home'; Pause 300; Add-Tags 'Work'
    New-Note 'new-canvas' 'Atlas board'
    @{ down = @{ x = 300; y = 200 } }; @{ up = @{ x = 300; y = 200 } }; Text 'Kilimanjaro notes'; Pause 300
    @{ wheel = -3; ctrl = $true }; Pause 200; @{ touchpad = @{ dx = -2400; dy = -1800 } }; Pause 900; Add-Tags 'Travel'
    New-Note 'new-pages' 'Sapphire plans'; Add-Tags 'Work', 'Deep work'
    New-Note 'new-pages' 'Obsidian draft'; Add-Tags 'Work'; Click 'note-more'; Wait 'note-menu-trash'; Click 'note-menu-trash'; Pause 300
    Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-add'; Text 'Call Quixote about the Sapphire ring'; Key 'enter'; Pause 300
)
$run = Invoke-Flumen $made (Save-Replay 'made' $steps) @('--report-pages')
Check (Ran $run $steps) "the library was made: the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
# Both typed lines are 26 bytes long, so the caret ends each at offset 26.
$typedLines = @($run.Pages | Where-Object { $_.Head -match '^(\d+):26$' } | ForEach-Object { [int]($_.Head -split ':')[0] })
$zanzibar = ($typedLines | Measure-Object -Maximum).Maximum - 1
Check ($typedLines.Count -gt 0 -and $zanzibar -gt 20) "the two lines were typed at the document's end, the first as block $zanzibar"

# From a note: the empty box lists the recent notes, typing narrows the
# rows, the arrows move the selection, hover follows the mouse, and Enter
# opens the selected row.
$fromHome = New-Data 'home' 'made'
$steps = @(
    ToHome; Pause 300; Search 's'; Pause 400; Search 'apph' | Select-Object -Skip 2; Pause 500
    Key 'down'; Pause 100; Key 'down'; Pause 100; Key 'up'; Pause 100; Key 'up'; Pause 100; Hover 'search-row' 1; Pause 500; Key 'enter'; Pause 500
)
$run = Invoke-Flumen $fromHome (Save-Replay 'home' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
"  Search, change by change:"; $run.Searches | ForEach-Object { "    $(Show-Search $_)" }
$empty = @($run.Searches | Where-Object { $_.Open -and $_.Query -eq '' })[0]
# The empty field lists every note, then the open tasks.
$listed = @($empty.Rows | Where-Object Kind -in 'pages', 'canvas', 'pdf' | ForEach-Object Title)
Check ($empty -and $listed.Count -eq 3 -and @($empty.Rows | Where-Object HitAt -ne '-').Count -eq 0) "Ctrl+K opens the search with the three notes listed ($($listed -join ', '))"
Check ($listed -notcontains 'Obsidian draft' -and $listed -notcontains 'Inbox') 'the empty box lists neither the trashed Space nor the Inbox'
$wide = @($run.Searches | Where-Object { $_.Shows -eq 's' })[-1]
$narrow = @($run.Searches | Where-Object { $_.Shows -eq 'sapph' })[0]
$two = 'query=[sapph] shows=[sapph] selected=0 rows=[pages:Sapphire plans@title | task:Call Quixote about the Sapphire ring@title]'
$twoAlt = 'query=[sapph] shows=[sapph] selected=0 rows=[task:Call Quixote about the Sapphire ring@title | pages:Sapphire plans@title]'
Check ($wide -and $narrow -and $wide.Rows.Count -gt $narrow.Rows.Count -and ((Show-Search $narrow) -ceq $two -or (Show-Search $narrow) -ceq $twoAlt)) "typing narrows the rows: s lists $($wide.Rows.Count), sapph the titled Space and the task ($(Show-Search $narrow))"
$picks = @($run.Searches | Where-Object { $_.Shows -eq 'sapph' } | ForEach-Object Selected) -join ','
# The two hits are followed by Browse files and Open a folder, so the
# second Down reaches the first of those.
Check ($picks -ceq '0,1,2,1,0,1') "Down moves the selection, Up moves it back, stopping at the first, and hover selects the row under the mouse ($picks)"
$opened = $narrow.Rows[1]
$closed = @($run.Searches | Where-Object { -not $_.Open })[-1]
$landed = if ($opened.Kind -eq 'task') { $t = After $run.Tasks $closed.At; $t -and $t.Highlight -ne '-' -and $t.Rows[[int]$t.Highlight] -ceq $opened.Title } else { $s = After $run.Spaces $closed.At; $s -and $s.Space -ceq $opened.Title }
Check ($landed) "Enter opens the selected row, $($opened.Kind) $($opened.Title)"

# From the editor: Esc and Ctrl+K close the search and give the editor its
# caret back, and a hit in a block puts the caret at the start of the match
# in view. The document opens at its start, at the top of its one
# flowing page.
$fromEditor = New-Data 'editor' 'made'
$steps = @(
    ToHome; ToList; Click 'tree-note' 2; Pause 1500
    Key 'ctrl-k'; Wait 'search-field'; Text 'zan'; Pause 300; Key 'escape'; Pause 300
    Key 'ctrl-k'; Wait 'search-field'; Pause 200; Key 'ctrl-k'; Pause 300
    Search 'zanz'; Pause 500; Key 'enter'; Pause 1200
    Search 'murren'; Pause 500; Key 'enter'; Pause 1200
)
$run = Invoke-Flumen $fromEditor (Save-Replay 'editor' $steps) @('--report-pages')
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
"  Search, change by change:"; $run.Searches | ForEach-Object { "    $(Show-Search $_)" }
"  Open Space, change by change:"; $run.Spaces | ForEach-Object { "    $($_.Space) focus=$($_.Focus)" }
"  Pages, change by change:"; $run.Pages | ForEach-Object { "    head=$($_.Head) caret-page=$($_.CaretPage) view-page=$($_.ViewPage) of $($_.Count)" }
$opens = @($run.Searches | Where-Object Open)
$closes = @($run.Searches | Where-Object { -not $_.Open } | Select-Object -Skip 1)
Check ($opens.Count -gt 0 -and $opens[0].Query -eq '' -and @($run.Spaces | Where-Object { $_.Space -eq '3 pages' -and $_.Focus -eq 'editor' -and $_.At -lt $opens[0].At }).Count -gt 0) 'Ctrl+K in the editor opens the search'
$back = @($closes | Select-Object -First 2 | ForEach-Object { (After $run.Spaces $_.At).Focus })
Check ($closes.Count -ge 2 -and ($back -join ',') -eq 'editor,editor') "Esc, and then Ctrl+K again, close the search and give the keys back to the editor ($($back -join ', '))"
$heads = @($run.Pages | ForEach-Object Head | Select-Object -Unique)
$zanz = "$zanzibar`:13"; $murren = "$($zanzibar + 1):19"
Check (($heads -join ' ') -ceq "0:0 $zanz $murren") "the caret stays at the document's start while the search opens and closes, then lands at each match: $zanz for zanz, $murren for murren ($($heads -join ' '))"
# The page flows as one sheet, so the jump shows as the view scrolled far
# down from the top, where the first line sits in the window.
foreach ($at in $zanz, $murren) {
    $shown = @($run.Pages | Where-Object Head -eq $at)[-1]
    Check ($shown -and $shown.CaretPage -eq $shown.ViewPage) "after the jump to $at the view shows the caret's page, $($shown.CaretPage) of $($shown.Count)"
}
$deepest = ($run.Firsts | Measure-Object -Minimum).Minimum
Check ($run.Firsts.Count -ge 2 -and $run.Firsts[0] -gt 0 -and $deepest -lt -1000) "the jumps scroll the view from the document's start down to the matches (first line at $(if ($run.Firsts.Count) { $run.Firsts[0] }), deepest $deepest)"
$hit = @($run.Searches | Where-Object { $_.Shows -eq 'zanz' })[0]
Check ($hit -and $hit.Rows.Count -eq 1 -and $hit.Rows[0].Kind -eq 'pages' -and $hit.Rows[0].HitAt -like 'block:*' -and $hit.Rows[0].Snippet -match '\[Zanzibar\]') "zanz finds the block, with Zanzibar highlighted in its snippet ($(Show-Search $hit) $($hit.Rows[0].Snippet))"
$last = @($closes)[-1]
Check ((After $run.Spaces $last.At).Focus -eq 'editor') 'after a jump the editor has the keys'

# A canvas hit pans so its box is centred, at the zoom the canvas had. The
# canvas opens where it was left, far from its one box.
$canvasHit = New-Data 'canvas' 'made'
$steps = @(ToHome; ToList; Click 'tree-note' 1; Pause 1000; Search 'kilim'; Pause 500; Key 'enter'; Pause 1200)
$run = Invoke-Flumen $canvasHit (Save-Replay 'canvas' $steps) @('--report-canvas')
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$hit = @($run.Searches | Where-Object { $_.Shows -eq 'kilim' })[0]
Check ($hit -and $hit.Rows.Count -eq 1 -and $hit.Rows[0].Kind -eq 'canvas' -and $hit.Rows[0].Title -ceq 'Atlas board' -and $hit.Rows[0].HitAt -like 'block:*') "kilim finds the canvas's box ($(Show-Search $hit))"
function Centre($c) { [pscustomobject]@{ X = $c.X + $c.W / [double]$c.Zoom / 2; Y = $c.Y + $c.H / [double]$c.Zoom / 2 } }
$box = @($run.Canvas | Where-Object { $_.Boxes.Count -gt 0 })[-1].Boxes[0]
$boxAt = [pscustomobject]@{ X = $box.X + $box.W / 2; Y = $box.Y + $box.H / 2 }
$before = Centre $run.Canvas[0]; $after = Centre $run.Canvas[-1]
$far = [math]::Sqrt([math]::Pow($before.X - $boxAt.X, 2) + [math]::Pow($before.Y - $boxAt.Y, 2))
$off = [math]::Max([math]::Abs($after.X - $boxAt.X), [math]::Abs($after.Y - $boxAt.Y))
Check ($far -gt 1000) ("the canvas opened with its view centred {0:N0} units from the box" -f $far)
Check ($off -lt 1 -and $run.Canvas[-1].Zoom -eq $run.Canvas[0].Zoom -and $run.Canvas[0].Zoom -ne "1.000000") ("after the jump the view is centred on the box, {0:N2} units off, at zoom {1}, as before ({2})" -f $off, $run.Canvas[-1].Zoom, $run.Canvas[0].Zoom)

# From the Tasks page: a task hit shows the task there.
$taskHit = New-Data 'task' 'made'
$steps = @(ToHome; Key 'ctrl-4'; Wait 'tasks-add'; Pause 200; Search 'quixo'; Pause 500; Key 'enter'; Pause 600)
$run = Invoke-Flumen $taskHit (Save-Replay 'task' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$hit = @($run.Searches | Where-Object { $_.Shows -eq 'quixo' })[0]
Check ((Show-Search $hit) -ceq 'query=[quixo] shows=[quixo] selected=0 rows=[task:Call Quixote about the Sapphire ring@title]') "Ctrl+K on the Tasks page opens the search, and quixo finds the task ($(Show-Search $hit))"
$shown = After $run.Tasks @($run.Searches | Where-Object { -not $_.Open })[-1].At
Check ($shown -and $shown.Highlight -ne '-' -and $shown.Rows[[int]$shown.Highlight] -ceq 'Call Quixote about the Sapphire ring') "Enter shows the task highlighted on the Tasks page (highlight=$($shown.Highlight))"

# A trashed note never shows, and a query with no hits says so.
$inboxHit = New-Data 'inbox' 'made'
$steps = @(ToHome; Search 'obsid'; Pause 500; Key 'escape'; Pause 200)
$run = Invoke-Flumen $inboxHit (Save-Replay 'inbox' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$none = @($run.Searches | Where-Object { $_.Shows -eq 'obsid' })[0]
Check ((Show-Search $none) -ceq "query=[obsid] shows=[obsid] selected=- rows=[] empty=[Nothing matches ${lq}obsid${rq}.]") "the trashed Space never shows, and the search says nothing matches ($(Show-Search $none))"

# Fast typing: every character goes in one turn, so each search is asked
# before the one before it answers. The rows only ever change to answer
# the text in the field, and a click opens a row.
$fast = New-Data 'fast' 'made'
$steps = @(ToHome; Key 'ctrl-k'; Wait 'search-field'; Text 'sapphire'; Pause 600; Click 'search-row' 0; Pause 600)
$run = Invoke-Flumen $fast (Save-Replay 'fast' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
"  Search, change by change:"; $run.Searches | ForEach-Object { "    $(Show-Search $_)" }
$stale = @(for ($k = 1; $k -lt $run.Searches.Count; $k++) {
        $s = $run.Searches[$k]
        if ($s.Shows -and $s.Shows -cne $run.Searches[$k - 1].Shows -and $s.Shows -cne $s.Query) { Show-Search $s }
    })
$answered = @($run.Searches | Where-Object Shows | ForEach-Object Shows | Select-Object -Unique)
Check ($stale.Count -eq 0 -and $answered[-1] -ceq 'sapphire') "the rows never change to answer an older text than the field's (answers shown: $($answered -join ', '))$(if ($stale) { " stale: $($stale -join '; ')" })"
$clicked = @($run.Searches | Where-Object { $_.Shows -eq 'sapphire' })[-1].Rows[0]
$s = After $run.Spaces @($run.Searches | Where-Object { -not $_.Open })[-1].At
Check ($s -and $clicked.HitAt -eq 'title' -and $s.Space -ceq $clicked.Title -and $s.Focus -eq 'editor') "a click on a title hit opens its Space as the list opens it, with the editor's keys ($($clicked.Title))"

# Tags in the query. # lists the tags in the rows' place, typing narrows
# them, Down moves the pick, and Tab or Enter completes the tag being typed,
# quoted when its name holds a space. A finished tag lists the Spaces that
# carry it, most recently used first, and words narrow them. Two tags must
# both be carried, a tag that is no tag says so, a tag hides the task, and
# Esc closes the suggestions before the search. Enter before the answer to
# an unknown tag, and a click on a suggestion, leave the field the keys.
# Then the document is opened, which makes it the most recently used
# carrier of Work, and tagged 5" pipe, which # completes with its quote.
function ClearField { (Key 'ctrl-a'); (Key 'backspace'); (Pause 300) }
$tagged = New-Data 'tags' 'made'
$steps = @(
    ToHome; Key 'ctrl-k'; Wait 'search-field'; Pause 300
    Text '#'; WaitAnswer '#'; Text 'w'; WaitAnswer '#w'; Key 'down'; Pause 300; Key 'tab'; WaitAnswer '#"Deep work" '
    ClearField; Text '#tr'; WaitAnswer '#tr'; Key 'enter'; WaitAnswer '#Travel '
    ClearField; Text '#work '; WaitAnswer '#work '; Text 'zanz'; WaitAnswer '#work zanz'
    ClearField; Text '#travel zanz'; WaitAnswer '#travel zanz'
    ClearField; Text '#work #"deep work" '; WaitAnswer '#work #"deep work" '
    ClearField; Text '#nope '; Together; Key 'enter'; WaitAnswer '#nope '; Text 'x'; WaitAnswer '#nope x'
    ClearField; Text '#w'; WaitAnswer '#w'; Click 'search-tag' 0; WaitAnswer '#Work '; Text 'sapph'; WaitAnswer '#Work sapph'
    ClearField; Text 'sapph'; WaitAnswer 'sapph'; ClearField; Text '#work sapph'; WaitAnswer '#work sapph'
    ClearField; Text '#'; WaitAnswer '#'; Key 'escape'; Pause 400; Key 'escape'; Pause 400
    ToList; Click 'tree-note' 2; Pause 1500
    Key 'ctrl-k'; Wait 'search-field'; Text '#work '; WaitAnswer '#work '; Key 'escape'; Pause 300
    Add-Tags '5" pipe'; Key 'ctrl-k'; Wait 'search-field'; Text '#5'; WaitAnswer '#5'; Key 'tab'; WaitAnswer '#"5"" pipe" '
)
$run = Invoke-Flumen $tagged (Save-Replay 'tags' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
"  Search, change by change:"; $run.Searches | ForEach-Object { "    $(Show-Search $_)" }
function Tags-Of($s) { @($s.Tags | ForEach-Object { "$($_.Name)$(if ($_.Selected) { '*' })" }) -join ' | ' }
function Suggesting([string]$query, [string]$tags) { @($run.Searches | Where-Object { $_.Open -and $_.Query -ceq $query -and (Tags-Of $_) -ceq $tags -and $_.Rows.Count -eq 0 -and -not $_.Empty }).Count -gt 0 }
function Answer([string]$query) { @($run.Searches | Where-Object { $_.Open -and $_.Query -ceq $query -and $_.Shows -ceq $query -and $_.Tags.Count -eq 0 })[-1] }
Check (Suggesting '#' 'Deep work* | Travel | Work') "# lists every tag, by name, in the rows' place, the first picked"
Check (Suggesting '#w' 'Work* | Deep work') 'typing narrows them: #w lists Work, which starts with w, before Deep work, which holds it'
Check (Suggesting '#w' 'Work | Deep work*') 'Down picks the next suggestion'
$tab = Answer '#"Deep work" '
Check ((Show-Search $tab) -ceq 'query=[#"Deep work" ] shows=[#"Deep work" ] selected=0 rows=[pages:Sapphire plans@title]') "Tab completes the picked tag, quoted since its name holds a space, and its carrier is listed ($(Show-Search $tab))"
$enter = Answer '#Travel '
Check ((Show-Search $enter) -ceq 'query=[#Travel ] shows=[#Travel ] selected=0 rows=[canvas:Atlas board@title]') "Enter completes #tr to #Travel and leaves the search open on its carrier ($(Show-Search $enter))"
$work = @($run.Searches | Where-Object { $_.Open -and $_.Shows -ceq '#work ' })
$first = 'query=[#work ] shows=[#work ] selected=0 rows=[pages:Sapphire plans@title | pages:3 pages@title]'
$reopened = 'query=[#work ] shows=[#work ] selected=0 rows=[pages:3 pages@title | pages:Sapphire plans@title]'
# The overlay drops a trashed Space from any answer itself, so this can't
# see the store leave the trashed carrier out. The store's test
# tags_alone_list_their_active_carriers_most_recently_used_first does.
Check ($work.Count -gt 0 -and (Show-Search $work[0]) -ceq $first) "#work lists its two active carriers, the one used last first ($(Show-Search $work[0]))"
Check ($work.Count -gt 1 -and (Show-Search $work[-1]) -ceq $reopened) "after the document is opened, #work lists it first ($(Show-Search $work[-1]))"
$narrow = Answer '#work zanz'
Check ($narrow -and $narrow.Rows.Count -eq 1 -and $narrow.Rows[0].Title -ceq '3 pages' -and $narrow.Rows[0].HitAt -like 'block:*' -and $narrow.Rows[0].Snippet -match '\[Zanzibar\]') "#work zanz narrows to the carrier's block that holds the word ($(Show-Search $narrow))"
$other = Answer '#travel zanz'
Check ((Show-Search $other) -ceq "query=[#travel zanz] shows=[#travel zanz] selected=- rows=[] empty=[Nothing matches ${lq}#travel zanz${rq}.]") "a word only another tag's Space holds finds nothing ($(Show-Search $other))"
$both = Answer '#work #"deep work" '
Check ((Show-Search $both) -ceq 'query=[#work #"deep work" ] shows=[#work #"deep work" ] selected=0 rows=[pages:Sapphire plans@title]') "two tags list only the Space that carries both ($(Show-Search $both))"
$unknown = Answer '#nope '
Check ((Show-Search $unknown) -ceq "query=[#nope ] shows=[#nope ] selected=- rows=[] empty=[No tag is named ${lq}nope${rq}.]") "a tag that is no tag lists nothing and names it ($(Show-Search $unknown))"
$typedOn = Answer '#nope x'
Check ($typedOn -and $typedOn.Empty -ceq "No tag is named ${lq}nope${rq}.") "Enter before that answer came opens nothing and leaves the field the keys: typing x after it searches #nope x ($(Show-Search $typedOn))"
$clickedTag = Answer '#Work sapph'
Check ((Show-Search $clickedTag) -ceq 'query=[#Work sapph] shows=[#Work sapph] selected=0 rows=[pages:Sapphire plans@title]') "a click on the Work suggestion completes #w to #Work and leaves the field the keys: typing sapph after it searches #Work sapph ($(Show-Search $clickedTag))"
$quoted = Answer '#"5"" pipe" '
Check ((Show-Search $quoted) -ceq 'query=[#"5"" pipe" ] shows=[#"5"" pipe" ] selected=0 rows=[pages:3 pages@title]') "Tab completes #5 to the tag 5`" pipe, quoted with its quote doubled, and finds the Space that carries it ($(Show-Search $quoted))"
$plain = Answer 'sapph'; $filtered = Answer '#work sapph'
Check (@($plain.Rows | Where-Object Kind -eq 'task').Count -eq 1 -and (Show-Search $filtered) -ceq 'query=[#work sapph] shows=[#work sapph] selected=0 rows=[pages:Sapphire plans@title]') "sapph finds the task, and #work sapph hides it ($(Show-Search $filtered))"
# The Esc case is the only place the field holds # with its suggestions
# closed: the snapshots after it, while the field still holds #, must all
# be open, and the next one must be the search closing.
$s = $run.Searches
$escaped = @(for ($k = 1; $k -lt $s.Count; $k++) { if ($s[$k].Open -and $s[$k].Query -ceq '#' -and $s[$k].Tags.Count -eq 0 -and $s[$k - 1].Query -ceq '#' -and $s[$k - 1].Tags.Count -gt 0) { $k } })
$afterEsc = if ($escaped) { @($s[$escaped[0]..($s.Count - 1)] | Where-Object { -not ($_.Open -and $_.Query -ceq '#') })[0] }
Check ($escaped.Count -eq 1 -and $afterEsc -and -not $afterEsc.Open) "Esc closes the suggestions and keeps the search open on # ($(if ($escaped) { Show-Search $s[$escaped[0]] })), and a second Esc closes the search ($(Show-Search $afterEsc))"

# Ctrl+K in the companion's icon and popup does nothing to the main
# window. Ctrl+K in the main window afterwards opens the search, so the
# report can see an opening when one happens.
$companion = New-Data 'companion'
$steps = @(
    Wait 'rail'; @{ wait = 'float-icon'; window = 'icon' }; @{ click = 'float-icon'; window = 'icon' }; @{ wait = 'float-field'; window = 'popup' }
    @{ key = 'ctrl-k'; window = 'popup' }; Pause 300; @{ key = 'ctrl-k'; window = 'icon' }; Pause 300
    Key 'ctrl-k'; Wait 'search-field'; Pause 200
)
$run = Invoke-Flumen $companion (Save-Replay 'companion' $steps) -Companion
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$mainKey = [long]([regex]::Match(@($run.Steps | Where-Object { $_ -like 'replay step=6 key *' })[0], 'unix-ms=(\d+)').Groups[1].Value)
$opened = @($run.Searches | Where-Object Open)
Check ($opened.Count -gt 0 -and @($opened | Where-Object { $_.At -lt $mainKey }).Count -eq 0) "Ctrl+K in the popup and on the icon opens nothing, and Ctrl+K in the main window then opens the search ($($opened.Count) open snapshots, the first $(if ($opened) { $opened[0].At - $mainKey }) ms after the main window's key)"

# The latency run on 1,000 generated Spaces. Each query is typed a
# character at a time, 150 ms apart, about a fast typist's pace, then the
# field is cleared.
$library = New-Data 'library'
$seeded = @(& "$examples\seed.exe" $library --library 1000)
if ($LASTEXITCODE -ne 0) { throw 'seed failed' }
$seeded | ForEach-Object { "  $_" }
$mostLine = [regex]::Match(($seeded -join "`n"), 'the most carried tag, (.+), is on (\d+) active Spaces')
if (-not $mostLine.Success) { throw "the seed named no most carried tag: $seeded" }
$most = $mostLine.Groups[1].Value; $mostCarriers = [int]$mostLine.Groups[2].Value
$mostTerm = if ($most -match '[\s"]') { '#"' + ($most -replace '"', '""') + '" ' } else { "#$most " }
$queries = @('a', 's', 't', 'm', 'p', 'c', 'r', 'f', 'b', 'k',
    'meeting', 'garden', 'review', 'budget', 'invoice', 'groceries', 'project', 'research',
    'plan week', 'garden notes', 'project review', 'draft report', 'next steps', 'follow up')
# The library seeds 24 tags. A query's tags go in at once, as a completed
# suggestion does, so only the finished tags are searched and timed, and a
# tag's words are then typed a character at a time.
$tagOnly = @('#work ', '#home ', '#reading ', '#études ', '#ideas ', '#travel ', '#"side project" ', '#q3 ', '#café ', '#money ',
    '#work #home ', '#reading #ideas ', '#travel #money ', '#études #café ', '#client #urgent ', '#q3 #q4 ', '#garden #family ', '#music #writing ', '#health #fitness ', '#archive #someday ')
$tagWords = @(@('#work ', 'budget'), @('#home ', 'garden'), @('#reading ', 'notes'), @('#travel ', 'plan'), @('#money ', 'invoice'), @('#research ', 'project'))
$typed = @($queries | ForEach-Object { $text = $_; 1..$text.Length | ForEach-Object { $text.Substring(0, $_) } }) + $tagOnly + @($mostTerm) + @($tagWords | ForEach-Object { $_[0] }) +
    @($tagWords | ForEach-Object { $tags = $_[0]; $words = $_[1]; 1..$words.Length | ForEach-Object { $tags + $words.Substring(0, $_) } })
$steps = @(Wait 'rail'; Key 'ctrl-k'; Wait 'search-field'; Pause 300
    foreach ($query in $queries) { Search $query | Select-Object -Skip 2; Pause 200; Key 'ctrl-a'; Key 'backspace'; Pause 300 }
    foreach ($query in $tagOnly) { Text $query; Pause 400; Key 'ctrl-a'; Key 'backspace'; Pause 300 }
    foreach ($pair in $tagWords) { Text $pair[0]; Pause 400; Search $pair[1] | Select-Object -Skip 2; Pause 200; Key 'ctrl-a'; Key 'backspace'; Pause 300 }
    Text $mostTerm; WaitAnswer $mostTerm)
$run = Invoke-Flumen $library (Save-Replay 'latency' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$all = Answer $mostTerm
$ids = @($all.Rows | ForEach-Object Id | Select-Object -Unique)
Check ($all -and $mostCarriers -gt 20 -and $all.Rows.Count -eq $mostCarriers -and $ids.Count -eq $mostCarriers -and @($all.Rows | Where-Object Kind -eq 'task').Count -eq 0) "$($mostTerm.Trim()) lists all $mostCarriers active Spaces the seed tagged $most, past the 20 a word search lists ($($all.Rows.Count) rows, $($ids.Count) distinct)"
$tagTerm = '#("[^"]*"|\S+)'
function Class([string]$query) {
    $tags = [regex]::Matches($query, $tagTerm).Count
    if ($tags -ge 2) { return '2 tags' }
    if ($tags -eq 1) { if (($query -replace $tagTerm, '').Trim()) { return 'tag + word' } else { return '1 tag' } }
    $words = @($query.Trim() -split '\s+')
    if ($words.Count -ge 2) { return '2 words' }
    switch ($words[0].Length) { 1 { '1 char' } 2 { '2 chars' } 3 { '3 chars' } 4 { '4 chars' } default { '5+ chars' } }
}
function Pct([double[]]$sorted, [double]$p) { $sorted[[math]::Min($sorted.Count - 1, [math]::Ceiling($p * $sorted.Count) - 1)] }
"  search-latency-ms per class, keystroke to the start of the frame after the one that drew the answer (reply-ms: keystroke to the store's reply):"
foreach ($class in '1 char', '2 chars', '3 chars', '4 chars', '5+ chars', '2 words', '1 tag', '2 tags', 'tag + word') {
    $asked = @($typed | Where-Object { (Class $_) -eq $class })
    $lines = @($run.Latency | Where-Object { (Class $_.Query) -eq $class })
    if ($lines.Count -eq 0) { Check $false "$class has latency lines (0 of $($asked.Count) queries drew)"; continue }
    $ms = [double[]]@($lines.Ms | Sort-Object); $reply = [double[]]@($lines.Reply | Sort-Object)
    "    {0,-10} n={1,3} of {2,3}  p50={3,6:N1}  p95={4,6:N1}  max={5,6:N1}   reply-ms p50={6,5:N1}  p95={7,5:N1}  max={8,5:N1}" -f $class, $lines.Count, $asked.Count, (Pct $ms 0.5), (Pct $ms 0.95), $ms[-1], (Pct $reply 0.5), (Pct $reply 0.95), $reply[-1]
    Check ((Pct $ms 0.95) -le $LatencyBound) ("{0}: p95 {1:N1} ms is within {2} ms" -f $class, (Pct $ms 0.95), $LatencyBound)
}

if ($Shots) {
    . "$PSScriptRoot\win.ps1"
    New-Item -ItemType Directory -Force $Shots | Out-Null
    function Save-Shot([string]$name, [string]$theme, [object[]]$shotSteps) {
        $dir = New-Data "shot-$theme-$name" 'library'
        $replay = Save-Replay "shot-$theme-$name" $shotSteps -gap 150 -quitAfter 6000
        $p = Start-Flumen $dir $replay @('--theme', $theme)
        try {
            $h = Wait-Window -ProcessId $p.Id
            Start-Sleep -Milliseconds (2500 + 150 * @($shotSteps).Count)
            Save-WindowShot $h (Join-Path $Shots "$name-$theme.png")
        } finally {
            if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
        }
    }
    foreach ($theme in 'light', 'dark') {
        Save-Shot 'search-empty' $theme @(ToHome; Key 'ctrl-k'; Wait 'search-field')
        Save-Shot 'search-pages' $theme @(ToHome; ToList; Click 'tree-note' 1; Pause 800; Key 'ctrl-k'; Wait 'search-field'; Text 'invoice draft')
        Save-Shot 'search-canvas' $theme @(ToHome; ToList; Click 'tree-note' 0; Pause 800; Key 'ctrl-k'; Wait 'search-field'; Text 'zinyal')
        Save-Shot 'search-none' $theme @(ToHome; Key 'ctrl-k'; Wait 'search-field'; Text 'zzqx')
        Save-Shot 'search-tags' $theme @(ToHome; Key 'ctrl-k'; Wait 'search-field'; Text '#s'; Key 'down')
    }
    "screenshots: $Shots"
}

if ($script:failures -gt 0) { "check-search failed: $script:failures of $($script:passes + $script:failures) checks"; exit 1 }
"check-search passed: $script:passes checks"
