# Proves tags in the notes bar in the running app: a row's tag picker making
# a new tag, putting an existing one typed in another case, and finding one
# by part of its name; a row's star; picked chips narrowing the bar with AND
# and showing first on a row; Starred setting the tags aside and back, and Clear
# the filters bringing the notes back; a chip's menu renaming a tag, a
# rename that merges two, a colour picked from its swatches, and delete
# after a confirm whose keys start on Cancel; the Trash keeping a note's
# tags and star; a restart that shows the same tags, colours, stars, and
# order; a new note in a folder shared with AI apps saying that they see
# it, for a few seconds; and, with the bar folded, a rename and a delete in
# the tags dialog and the question before a move. Focus 1.0's star and tag
# row on the open note are gone: a note's tags are set from its row's menu
# or its page's menu.
#   pwsh -File scripts/check-tags.ps1
# It sends no input through Windows and never takes the foreground. Every
# launch passes --no-activate and --no-companion and drives the window with
# --replay, and reads the bar's spaces-list, spaces-tag, and spaces-row lines
# from --report-focus.
#
# Before Enter in the tag picker a replay waits for the probe
# `tag-picker-typed`, whose index is how many characters the field held in
# the frame that painted it, so Enter picks from the rows that frame listed.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-tags')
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
function Unquote([string]$s) { $s -replace '\\"', '"' -replace '\\\\', '\' }
function Names([string]$list) { @([regex]::Matches($list, $q) | ForEach-Object { Unquote $_.Groups[1].Value }) }
# Each bar as the report printed it, as one line of text a check compares
# whole: `trash=false fav=false tags=[home+ teal, Work blue] rows=[Seeded
# Space 1* {home,Work}] popover=- notice=[] focus=list`.
function Read-Report([string[]]$lines) {
    $bars = [Collections.Generic.List[object]]::new()
    $bar = $null
    foreach ($line in $lines) {
        if ($line -match "^spaces-list snapshot=\d+ view=(\w+) rows=\d+ trashed=\d+ sort=\w+ kind=\S+ favorites=(\w+) scratch=\w+ query=$q tree-picks=\[.*?\] picked=\d+ popover=(.*) picker=(-|$q) notice=$q empty=(-|$q) focus=(.*) unix-ms=\d+$") {
            $bar = [pscustomobject]@{
                Trash = $Matches[1] -eq 'trash'; Fav = $Matches[2]; Popover = $Matches[4]; Notice = Unquote $Matches[7]
                Empty = if ($Matches[8] -eq '-') { '' } else { Unquote $Matches[9] }; Focus =$Matches[10]
                Tags = [Collections.Generic.List[string]]::new(); Rows = [Collections.Generic.List[string]]::new()
            }
            $bars.Add($bar)
        } elseif ($line -match "^spaces-tag ix=\d+ name=$q picked=(\w+) color=(\w+)$") {
            $bar.Tags.Add("$(Unquote $Matches[1])$(if ($Matches[2] -eq 'true') { '+' }) $($Matches[3])")
        } elseif ($line -match "^spaces-row ix=\d+ title=$q kind=\w+ star=(\w+) tags=\[(.*)\] linked=\w+$") {
            $bar.Rows.Add("$(Unquote $Matches[1])$(if ($Matches[2] -eq 'true') { '*' }) {$((Names $Matches[3]) -join ',')}")
        } elseif ($line -like 'spaces-list *' -or $line -like 'spaces-tag *' -or $line -like 'spaces-row *') {
            throw "a report line the check can't read: $line"
        }
    }
    [pscustomobject]@{ Bars = $bars.ToArray(); Steps = @($lines | Where-Object { $_ -like 'replay step=*' }) }
}
function Show($b) {
    "trash=$($b.Trash.ToString().ToLower()) fav=$($b.Fav) tags=[$($b.Tags -join ', ')] rows=[$($b.Rows -join ' | ')]$(if ($b.Empty) { " empty=[$($b.Empty)]" }) popover=$($b.Popover) notice=[$($b.Notice)] focus=$($b.Focus)"
}
# Whether some bar the run drew matches `$like`, a -like pattern over Show.
function Has($run, [string]$like) { @($run.Bars | Where-Object { (Show $_) -like $like }).Count -gt 0 }
function Last($run) { Show ($run.Bars | Select-Object -Last 1) }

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
# Opens row `ix`'s tag picker, and types and enters each name.
function Tag-Row([int]$ix, [string[]]$names) {
    RightClick 'tree-note' $ix; Wait 'row-menu-tags'; Click 'row-menu-tags'; Wait 'tag-picker-field'
    foreach ($n in $names) { Text $n; Wait 'tag-picker-typed' $n.Length; Key 'enter' }
    Key 'escape'; Pause 200
}

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$dir = Join-Path $Data 'tags'
& "$examples\seed.exe" $dir 3 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed failed' }

# The bar lists the newest first: Seeded Space 3, 2, 1. Each tag's colour
# comes from its name until one is picked.
$S1 = 'Seeded Space 1'; $S2 = 'Seeded Space 2'; $S3 = 'Seeded Space 3'
$steps = @(
    Wait 'tree-note' 2
    # 1. Tags from the rows' pickers: two new ones, one typed in capitals, one by part of its name.
    Tag-Row 2 @('Work', 'home')
    Tag-Row 1 @('WORK')
    Tag-Row 0 @('ho')
    # 2. A row's star.
    RightClick 'tree-note' 1; Wait 'row-menu-star'; Click 'row-menu-star'; Pause 200
    # 3. The filter: home, then home and Work, then Starred, which sets them aside,
    # Starred again, which brings them back, then Clear from the filter card.
    Click 'notes-filter'; Wait 'filter-tag' 0; Click 'filter-tag' 0; Pause 200; Click 'filter-tag' 1; Pause 200
    Click 'filter-toggle' 2; Pause 200; Click 'filter-toggle' 2; Pause 200
    Click 'notes-filter'; Wait 'filter-clear'; Click 'filter-clear'; Pause 200
    Click 'filter-tag' 1; Pause 200; Click 'filter-tag' 1; Pause 200
    # 4. Rename Work to Deep work from its chip's menu.
    RightClick 'filter-tag' 1; Wait 'tag-menu-rename'; Click 'tag-menu-rename'; Wait 'tag-rename-field'
    Key 'ctrl-a'; Text 'Deep work'; Key 'enter'; Pause 300
    # 5. A colour for Deep work, which sorts first now.
    RightClick 'filter-tag' 0; Wait 'tag-swatch' 4; Click 'tag-swatch' 4; Pause 200; Key 'escape'; Pause 200
    # 6. Rename home onto Deep work's name: the two merge.
    RightClick 'filter-tag' 1; Wait 'tag-menu-rename'; Click 'tag-menu-rename'; Wait 'tag-rename-field'
    Key 'ctrl-a'; Text 'deep WORK'; Key 'enter'; Pause 300
    # 7. A tag only Seeded Space 3 carries, then deleted after the confirm.
    Tag-Row 0 @('Errands')
    RightClick 'filter-tag' 1; Wait 'tag-menu-delete'; Click 'tag-menu-delete'; Wait 'delete-confirm'; Pause 200
    Click 'delete-confirm'; Pause 300
    # 8. Seeded Space 2 to the Trash, which keeps its tags and star.
    RightClick 'tree-note' 1; Wait 'row-menu-trash'; Click 'row-menu-trash'; Pause 300
    Click 'filter-toggle' 4; Pause 300; Click 'filter-toggle' 4; Pause 300
)
$run = Invoke-Flumen $dir (Save-Replay 'tags' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
"  last: $(Last $run)"

$work = @($run.Bars | ForEach-Object { $_.Tags } | Where-Object { $_ -like 'Work *' } | Select-Object -First 1)
$workColor = if ($work) { ($work -split ' ')[-1] } else { '?' }
Check (Has $run "*tags=``[home *, Work *``] rows=``[$S3 {} | $S2 {} | $S1 {home,Work}``]*") 'Enter in a row''s picker makes each new tag and puts it on the note'
Check ((Has $run "*rows=``[$S3 {} | $S2 {Work} | $S1 {home,Work}``]*") -and @($run.Bars | ForEach-Object { $_.Tags } | Where-Object { $_ -clike 'WORK *' }).Count -eq 0) 'typed in capitals, the existing tag goes on, and no second one is made'
Check (Has $run "*rows=``[$S3 {home} | $S2 {Work} | $S1 {home,Work}``]*") 'part of a name finds the tag'
Check (Has $run "*rows=``[$S3 {home} | $S2``* {Work} | $S1 {home,Work}``]*") 'a click on a row''s star stars the note without opening it'
Check (Has $run "*tags=``[home+ *, Work *``] rows=``[$S3 {home} | $S1 {home,Work}``]*") 'a picked chip narrows the bar to the notes that carry it'
Check (Has $run "*tags=``[home+ *, Work+ *``] rows=``[$S1 {home,Work}``]*") 'two picked chips keep only the notes that carry both'
$shown = @($run.Bars | ForEach-Object { Show $_ })
$starAt = [array]::FindIndex($shown, [Predicate[string]]{ param($s) $s -like "*fav=true tags=``[home *, Work *``] rows=``[$S2``* {Work}``]*" })
Check ($starAt -ge 0) 'Starred sets the picked tags aside and lists only the starred note'
Check ($starAt -ge 0 -and @($shown[$starAt..($shown.Count - 1)] | Where-Object { $_ -like "*fav=false tags=``[home+ *, Work+ *``] rows=``[$S1 {home,Work}``]*" }).Count -gt 0) 'Starred again brings back the picked tags'
Check (Has $run "trash=false fav=false tags=``[home *, Work *``] rows=``[$S3 {home} | $S2``* {Work} | $S1 {home,Work}``]*") 'Clear the filters brings every note back'
Check (Has $run "*tags=``[home *, Work+ *``] rows=``[$S2``* {Work} | $S1 {Work,home}``]*") 'a row shows its picked tags before the others'
Check (Has $run "*tags=``[Deep work *, home *``] rows=``[$S3 {home} | $S2``* {Deep work} | $S1 {Deep work,home}``]*") 'a rename from the chip''s menu renames the tag on every note'
Check (Has $run "*tags=``[Deep work teal, home *``]*" -and $workColor -ne 'teal') "a swatch picks the tag's colour (it took $workColor from its name before)"
Check (Has $run "*tags=``[deep WORK teal``] rows=``[$S3 {deep WORK} | $S2``* {deep WORK} | $S1 {deep WORK}``]*notice=``[Merged *home* into *deep WORK*.``]*") 'renaming onto another tag''s name merges them under the typed name, keeps the colour, and says so'
Check (Has $run '*popover=delete:"Errands":1 *focus=confirm-keep') 'the delete confirm says how many notes carry the tag, with the keys on Cancel'
Check (Has $run "*tags=``[deep WORK teal``] rows=``[$S3 {deep WORK} | $S2``* {deep WORK} | $S1 {deep WORK}``]*notice=``[Deleted the tag *Errands*.``]*") 'Delete takes the tag off and says so'
Check (Has $run "trash=true fav=false tags=``[deep WORK teal``] rows=``[$S2``* {deep WORK}``]*") 'the Trash keeps the note''s tags and star'

# A restart shows the same tags, colours, stars, and order.
$again = Invoke-Flumen $dir (Save-Replay 'again' @(Wait 'tree-note' 1; Pause 300))
$first = $again.Bars | Select-Object -First 1
Check ($first -and (Show $first) -like "trash=false fav=false tags=``[deep WORK teal``] rows=``[$S3 {deep WORK} | $S1 {deep WORK}``]*") "after a restart the bar has the same tags, colour, and notes ($(if ($first) { Show $first }))"

# A folder shares its notes by the sharing tag, so a note made in a shared
# one says that AI apps see it, and the line goes by itself after 6 seconds.
# The same folder says nothing before it is shared.
$dir = Join-Path $Data 'shared'
& "$examples\seed.exe" $dir 1 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed failed' }
$steps = @(
    Wait 'tree-note' 0; Click 'tree-new-folder'; Wait 'folder-rename-field'; Text 'Team'; Key 'enter'; Pause 300
    RightClick 'tree-folder'; Wait 'folder-new-page'; Click 'folder-new-page'; Pause 600
    RightClick 'tree-folder'; Wait 'folder-share'; Click 'folder-share'; Pause 600
    RightClick 'tree-folder'; Wait 'folder-new-page'; Click 'folder-new-page'; Pause 6600
    RightClick 'tree-folder'; Wait 'folder-new-space'; Click 'folder-new-space'; Pause 6600
)
$run = Invoke-Flumen $dir (Save-Replay 'shared' $steps)
Check (Ran $run $steps) "the shared folder's replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$said = @(); foreach ($b in $run.Bars) { if (-not $said.Count -or $said[-1] -cne $b.Notice) { $said += $b.Notice } }
$line = 'Connected AI apps see the new note, as ?Team? is shared.'
$sharedAt = [array]::FindIndex([string[]]$said, [Predicate[string]]{ param($s) $s -clike 'Shared ?Team? with AI apps.' })
$lineAt = @(0..($said.Count - 1) | Where-Object { $said[$_] -clike $line })
Check ($sharedAt -ge 0 -and @($lineAt | Where-Object { $_ -lt $sharedAt }).Count -eq 0) 'a new note in a folder that is not shared says nothing'
Check ($lineAt.Count -eq 2) "a new page and a new space in a shared folder each say that AI apps see them (notices: $($said -join ' | '))"
Check ($lineAt.Count -eq 2 -and @($lineAt | Where-Object { $said[$_ + 1] -ceq '' }).Count -eq 2) 'the line goes by itself each time'

# With the notes bar folded: a rename and a delete in the tags dialog of the
# open note, whose field and question stand in the tag's row, then a move
# into a shared folder, whose question opens the bar. Each wait fails the
# replay when what it waits for shows nowhere.
$dir = Join-Path $Data 'folded'
& "$examples\seed.exe" $dir 1 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed failed' }
$steps = @(
    Wait 'tree-note' 0; Tag-Row 0 @('Work', 'home')
    Click 'tree-new-folder'; Wait 'folder-rename-field'; Text 'Team'; Key 'enter'; Pause 300
    RightClick 'tree-folder'; Wait 'folder-share'; Click 'folder-share'; Pause 600
    Click 'tree-note' 1; Wait 'note-more'; Key 'ctrl-2'; Pause 400
    Click 'note-more'; Wait 'note-menu-tags'; Click 'note-menu-tags'; Wait 'tags-dialog-manage'; Click 'tags-dialog-manage'
    Wait 'manage-rename' 1; Click 'manage-rename' 1; Wait 'tag-rename-field'; Key 'escape'
    Wait 'manage-rename' 1; Click 'manage-rename' 1; Wait 'tag-rename-field'; Key 'ctrl-a'; Text 'Deep work'; Key 'enter'; Pause 400
    Click 'note-more'; Wait 'note-menu-tags'; Click 'note-menu-tags'; Wait 'tags-dialog-manage'; Click 'tags-dialog-manage'
    Wait 'manage-delete' 1; Click 'manage-delete' 1; Wait 'delete-confirm'; Click 'delete-confirm'; Pause 400
    Click 'note-more'; Wait 'note-menu-move'; Click 'note-menu-move'; Wait 'move-picker-field'; Text 'Team'; Pause 200; Key 'enter'
    Wait 'share-confirm'; Click 'share-confirm'; Pause 600
)
$run = Invoke-Flumen $dir (Save-Replay 'folded' $steps)
Check (Ran $run $steps) "with the bar folded, a tag's rename and delete and a move's question all show ($($run.Steps.Count) step lines)"
Check (Has $run "*tags=``[ai *, Deep work *``] rows=``[$S1 {ai,Deep work}``]*notice=``[Moved *$S1* to Team.``]*") 'the rename, the delete and the move are done'

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
"$($script:passes) passed, $($script:failures) failed"
if ($script:failures -gt 0) { exit 1 }
