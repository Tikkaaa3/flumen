# The smoke check of the notes bar and scratch notes, in the running app,
# about ten steps on the main path. A start with no tabs shows Home and makes
# no note. Ctrl+N then opens a scratch note with the caret in it, and what is
# typed names it after its first line.
# Notes on the rail folds the bar away and opens it again. The bar sorts by
# name, then filters to scratch notes, then by a tag and a kind together.
# Ctrl+1 starts another scratch note in a new tab, typing names it, and a
# rename in the name field fixes its name and takes the scratch tag off. A
# scratch note left empty goes when its tab closes. Scratch notes outside a
# folder keep out of the whole list, but the open one, and show under
# Scratch beside Starred, which a drag out of it takes a note from. Another tag takes the
# scratch tag off a scratch note, and Link to a task in the note's menu
# links it to a new task named after it. A restart brings the tabs back and keeps the names.
# The companion's Enter-saves-a-scratch-note is in check-float's popup part.
#   pwsh -File scripts/check-notes.ps1
# It sends no input through Windows and never takes the foreground. Every
# launch passes --no-activate and --no-companion and drives the window with
# --replay, and reads the tabs and the bar from --report-focus.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-notes')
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

$q = '"((?:[^"\\]|\\.)*)"'
function Names([string]$list) { @([regex]::Matches($list, $q) | ForEach-Object { $_.Groups[1].Value -replace '\\"', '"' }) }
# Every tabs, bar, open note, and Linked line the report printed, in order.
function Read-Report([string[]]$lines) {
    $tabs = [Collections.Generic.List[object]]::new()
    $bars = [Collections.Generic.List[object]]::new()
    $notes = [Collections.Generic.List[object]]::new()
    $linked = [Collections.Generic.List[object]]::new()
    $bar = $null
    foreach ($line in $lines) {
        if ($line -match "^tabs snapshot=\d+ view=(\S+) tabs=\[(.*)\] active=(\d+) side=(-|$q) keys=(\w+) bar=(\w+) unix-ms=\d+$") {
            $tabs.Add([pscustomobject]@{ View = $Matches[1]; Tabs = @(Names $Matches[2]); Active = [int]$Matches[3]; Bar = $Matches[7] })
        } elseif ($line -match "^spaces-list snapshot=\d+ view=(\w+) rows=(\d+) trashed=\d+ sort=(\w+) kind=(\S+) favorites=(\w+) scratch=(\w+) query=$q tree-picks=\[.*?\] picked=(\d+) ") {
            $bar = [pscustomobject]@{
                View = $Matches[1]; Sort = $Matches[3]; Kind = $Matches[4]; Favorites = $Matches[5] -eq 'true'
                Scratch = $Matches[6] -eq 'true'; Picked = [int]$Matches[8]; Rows = [Collections.Generic.List[object]]::new()
            }
            $bars.Add($bar)
        } elseif ($line -match "^spaces-row ix=\d+ title=$q kind=(\w+) star=(\w+) tags=\[(.*)\] linked=(\w+)$") {
            $bar.Rows.Add([pscustomobject]@{ Title = ($Matches[1] -replace '\\"', '"'); Kind = $Matches[2]; Tags = @(Names $Matches[4]); Linked = $Matches[5] -eq 'true' })
        } elseif ($line -match "^space-tags snapshot=\d+ space=$q row=\w+ star=\w+ picker=\S+ focus=(\S+) tags=\[(.*)\] unix-ms=\d+$") {
            $notes.Add([pscustomobject]@{ Name = $Matches[1]; Focus =$Matches[2]; Tags = @(Names $Matches[3]) })
        } elseif ($line -match "^linked snapshot=\d+ space=$q count=(\d+) open=\w+ unix-ms=\d+$") {
            $linked.Add([pscustomobject]@{ Name = $Matches[1]; Count = [int]$Matches[2] })
        } elseif ($line -like 'spaces-list *' -or $line -like 'tabs *' -or $line -like 'spaces-row *') {
            throw "a report line the check can't read: $line"
        }
    }
    [pscustomobject]@{
        Tabs = $tabs.ToArray(); Bars = $bars.ToArray(); Notes = $notes.ToArray(); Linked = $linked.ToArray()
        Steps = @($lines | Where-Object { $_ -like 'replay step=*' })
    }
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
    # The notes bar starts folded. These replays click its rows, so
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

function Click([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth } }
function RightClick([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth; button = 'right' } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Pause([int]$ms) { @{ pause = $ms } }
function Ran($run, [object[]]$steps) { $run.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1 }
function Has($items, [scriptblock]$test) { @($items | Where-Object $test).Count -gt 0 }
function Titles($bar) { @($bar.Rows | ForEach-Object Title) }
function Row($bar, [string]$title) { @($bar.Rows | Where-Object Title -ceq $title) | Select-Object -First 1 }

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$dir = Join-Path $Data 'notes'
& "$examples\seed.exe" $dir --notes | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed failed' }

# The seed's active notes, and the two that are scratch notes.
$seeded = @('Lisbon plan', 'Project board', 'Books to read', 'Quarterly report', 'Call the dentist', 'Idea: a shelf for the hall', 'Ideas')
$steps = @(
    # 1. No tabs to bring back: Home. Ctrl+N opens a scratch note with the
    #    caret in it, and the first thing typed names it. It folds the bar
    #    away, and Notes on the rail opens it again.
    Wait 'home-content'; Pause 300; Key 'ctrl-n'; Wait 'note-name'; Pause 300; Text 'Shopping list'; Key 'enter'; Text 'bread'; Pause 400
    Click 'rail' 1; Wait 'notes-bar'; Pause 300
    # 2. Notes on the rail folds the bar away and opens it again, and so
    #    does the notes bar's button in the title bar.
    Click 'rail' 1; Pause 300; Click 'rail' 1; Wait 'notes-bar'; Pause 300
    Click 'notes-bar-toggle'; Pause 300; Click 'notes-bar-toggle'; Wait 'notes-bar'; Pause 300
    # 3. Sort by name, then only the scratch notes, then a tag and a kind together.
    Click 'notes-sort'; Wait 'notes-sort-item' 3; Click 'notes-sort-item' 3; Pause 300
    Click 'notes-filter'; Wait 'filter-toggle' 3; Click 'filter-toggle' 3; Pause 300
    Click 'filter-toggle' 3; Pause 200
    Wait 'filter-tag' 2; Click 'filter-tag' 2; Click 'filter-toggle' 0; Pause 300
    Click 'filter-toggle' 0; Click 'filter-tag' 2; Click 'notes-filter'; Pause 300
    # 4. Scratch on the rail: a new note page in a new tab, named by its first line.
    Click 'rail' 0; Wait 'note-name'; Pause 300; Text 'Buy milk'; Pause 400
    # 5. A rename fixes the name, and more typing leaves it alone.
    Key 'f2'; Key 'ctrl-a'; Text 'Errands'; Key 'enter'; Pause 300; Text ' and eggs'; Pause 400
    # 6. A scratch note left empty goes when its tab closes. Scratch folded
    # the bar away, so Notes on the rail opens it again and it lists the note.
    Key 'ctrl-1'; Wait 'note-name'; Pause 300; Click 'rail' 1; Wait 'notes-bar'; Pause 300; Key 'ctrl-w'; Pause 400
    # 7. Another tag takes the scratch tag off a scratch note.
    # Under Scratch, sorted by name, row 0 is the scratch note "Call the
    # dentist". Then a drag of "Idea: a shelf for the hall" out to the top
    # level takes it out of Scratch, and Scratch again shows every note.
    Wait 'notes-scratch'; Click 'notes-scratch'; Wait 'tree-note' 0; RightClick 'tree-note' 0; Wait 'row-menu-tags'; Click 'row-menu-tags'
    Wait 'tag-picker-field'; Text 'work'; Key 'enter'; Key 'escape'; Pause 300
    @{ drag = 'tree-note'; nth = 0; to = 'tree-head'; to_nth = 0 }; Pause 300
    Click 'notes-scratch'; Pause 300
    # 8. Link to a task in the note's `...` links it to a new task named after it.
    Click 'note-more'; Wait 'note-menu-link'; Click 'note-menu-link'; Wait 'link-picker-item' 0; Click 'link-picker-item' 0; Wait 'space-linked'; Pause 400
)
$run = Invoke-Flumen $dir (Save-Replay 'notes' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"

$first = $run.Tabs | Select-Object -First 1
Check ($first -and $first.View -eq 'home' -and $first.Tabs.Count -eq 0) "a start with no tabs shows Home and an empty strip ($(if ($first) { "$($first.View) [$($first.Tabs -join ', ')]" }))"
$atHome = $run.Bars | Select-Object -First 1
Check ($atHome -and (Titles $atHome) -cnotcontains 'Untitled') "it makes no note ($(if ($atHome) { (Titles $atHome) -join ', ' }))"
Check (Has $run.Tabs { $_.View -eq 'note' -and ($_.Tabs -join '|') -ceq 'Untitled' }) "Ctrl+N from Home opens a scratch note as the only tab"
Check (Has $run.Notes { $_.Name -ceq 'Untitled' -and $_.Focus -eq 'editor' }) "the new note has the caret in its editor"
Check (Has $run.Tabs { ($_.Tabs -join '|') -ceq 'Shopping list' }) "typing names it after its first line"
$named = $run.Bars | Where-Object { Row $_ 'Shopping list' } | Select-Object -First 1
Check ($named -and (Row $named 'Shopping list').Tags -contains 'scratch') "it is a scratch note in the bar ($(if ($named) { (Row $named 'Shopping list').Tags -join ', ' }))"

# The bar as each step left it: Ctrl+N folds it and Notes opens it, then
# Notes and the title bar's button each fold it and open it again.
$bars = @($run.Tabs | ForEach-Object Bar)
$turns = @(for ($k = 0; $k -lt $bars.Count; $k++) { if ($k -eq 0 -or $bars[$k] -ne $bars[$k - 1]) { $bars[$k] } })
Check (($turns | Select-Object -First 5) -join ' ' -ceq 'open closed open closed open') "Notes on the rail folds the bar away and opens it again ($($turns -join ' '))"
Check (($turns | Select-Object -Skip 5 -First 2) -join ' ' -ceq 'closed open') "the title bar's notes bar button folds the bar away and opens it again"

$byName = $run.Bars | Where-Object { $_.Sort -eq 'name' -and -not $_.Scratch -and $_.Picked -eq 0 -and $_.Kind -eq '-' } | Select-Object -First 1
# The seed's two scratch notes keep out of the whole list; the open
# "Shopping list" shows though it is one too.
$sorted = [string[]]@(($seeded | Where-Object { $_ -notin 'Call the dentist', 'Idea: a shelf for the hall' }) + 'Shopping list')
[Array]::Sort($sorted, [Comparison[string]] { param($a, $b) [string]::CompareOrdinal($a.ToLowerInvariant(), $b.ToLowerInvariant()) })
Check ($byName -and ((Titles $byName) -join '|') -ceq ($sorted -join '|')) "sorting by name lists the notes by name ($(if ($byName) { (Titles $byName) -join ', ' }))"
$scratch = $run.Bars | Where-Object { $_.Scratch } | Select-Object -First 1
$wanted = @('Call the dentist', 'Idea: a shelf for the hall', 'Shopping list')
Check ($scratch -and ((Titles $scratch) -join '|') -ceq ($wanted -join '|')) "the Scratch filter lists only scratch notes ($(if ($scratch) { (Titles $scratch) -join ', ' }))"
$both = $run.Bars | Where-Object { $_.Kind -eq 'pages' -and $_.Picked -eq 1 } | Select-Object -First 1
$tagged = $run.Bars | Where-Object { $_.Kind -eq '-' -and $_.Picked -eq 1 -and -not $_.Scratch } | Select-Object -First 1
Check ($both -and $tagged -and $both.Rows.Count -lt $tagged.Rows.Count -and @($both.Rows | Where-Object Kind -ne 'page').Count -eq 0 -and $both.Rows.Count -gt 0) "a tag and a kind combine ($(if ($tagged) { (Titles $tagged) -join ', ' }) then $(if ($both) { (Titles $both) -join ', ' }))"

Check (Has $run.Tabs { $_.Tabs.Count -eq 2 -and $_.Active -eq 1 -and $_.Tabs[1] -ceq 'Buy milk' }) "Scratch opens a new tab and typing names its note"
$renamed = $run.Bars | Where-Object { Row $_ 'Errands' } | Select-Object -Last 1
Check (Has $run.Tabs { $_.Tabs -ccontains 'Errands' } -and -not (Has $run.Tabs { $_.Tabs -ccontains 'Buy milk and eggs' })) "a rename fixes the name, and typing on its first line leaves it alone"
Check ($renamed -and (Row $renamed 'Errands').Tags -notcontains 'scratch') "the rename takes the scratch tag off ($(if ($renamed) { (Row $renamed 'Errands').Tags -join ', ' }))"

Check (Has $run.Tabs { $_.Tabs.Count -eq 3 -and $_.Tabs[2] -ceq 'Untitled' }) "Ctrl+1 opens a third tab"
$last = $run.Bars | Select-Object -Last 1
$after = $run.Tabs | Select-Object -Last 1
Check ((Has $run.Bars { (Titles $_) -ccontains 'Untitled' }) -and $after.Tabs.Count -eq 2 -and $last -and (Titles $last) -cnotcontains 'Untitled') "closing the empty scratch note's tab removes it ($(if ($last) { (Titles $last) -join ', ' }))"
$retagged = Row ($run.Bars | Select-Object -Last 1) 'Call the dentist'
Check ($retagged -and ($retagged.Tags -join '|') -ceq 'work') "another tag takes the scratch tag off ($(if ($retagged) { $retagged.Tags -join ', ' }))"
$dragged = Row ($run.Bars | Select-Object -Last 1) 'Idea: a shelf for the hall'
Check ($dragged -and $dragged.Tags -notcontains 'scratch') "a drag out of Scratch takes the note out and into the list ($(if ($dragged) { $dragged.Tags -join ', ' } else { 'not listed' }))"
Check (Has $run.Linked { $_.Name -ceq 'Errands' -and $_.Count -eq 1 }) "Link to a task in the note's menu links the note to a new task named after it"
Check (Has $run.Bars { (Row $_ 'Errands') -and (Row $_ 'Errands').Linked }) "its row shows the link icon"

# 9. A restart brings back the tabs and keeps the names.
$restart = @(Wait 'note-name'; Pause 600)
$again = Invoke-Flumen $dir (Save-Replay 'restart' $restart)
Check (Ran $again $restart) "the restart's replay ran"
$back = $again.Tabs | Select-Object -Last 1
Check ($back -and ($back.Tabs -join '|') -ceq 'Shopping list|Errands' -and $back.Active -eq 1) "a restart brings back the tabs ($(if ($back) { $back.Tabs -join ', ' }), active $(if ($back) { $back.Active }))"

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
"$($script:passes) passed, $($script:failures) failed"
if ($script:failures -gt 0) { exit 1 }
