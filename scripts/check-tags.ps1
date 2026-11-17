# Proves tags and the star on the Spaces page in the running app: tagging
# an open Space with a new tag, with an existing one typed in another case,
# and with one a partial name finds, taking a tag off by its x and by the
# picker so that it disappears, the star in the open Space and on a list
# row, each tab with its order, its 14-day cutoff, and its empty state, two
# picked tags narrowing with AND and showing first on a row, rename, a
# rename that merges, a rename cancelled, delete after a confirm whose keys
# start on Cancel, a second click closing `+ Tag`'s and `...`'s popovers,
# the Trash keeping a Space's tags and star, a tag only the Trash carries,
# the keys on every new control, the Inbox with no tag row or star, and
# restarts that show the same tags, stars, and order. Then a row's menu,
# from a right-click, from its `...`, and from the keys: rename, the star,
# its tag picker, and Move to Trash, in All, Recent, and Favorites, with
# no menu on the Trash's rows or the Inbox's, the keys on the list when an
# item takes the row out, and a row's menu, field, or `...` letting go of
# the keys as a wheel scrolls the row out of view.
#   pwsh -File scripts/check-tags.ps1 [-Shots <folder>]
# It sends no input through Windows and never takes the foreground. Every
# launch passes --no-activate and --no-companion and drives the window with
# --replay, whose click and wait steps name probes the page paints, and
# --report-focus, whose spaces-list and space-tags lines the checks read.
#
# A replay `key` step sends only the key's press, and GPUI clicks a focused
# control when the key comes up, so Enter on a control is a key step and a
# release step. Before Enter in the tag picker a replay waits for the probe
# `tag-picker-typed`, whose index is how many characters the field held in
# the frame that painted it, so the report has the rows that frame listed.
# The row menu's steps wait the same way for the frame that shows what a
# step did, such as `spaces-list-keys` or `row-more-keys`, which paint only
# while the list or that row's `...` has the keys, and their checks name
# states the run reached one right after another.
#
# With -Shots it also saves PrintWindow captures, in light and in dark, of
# an open Space with tags, its picker, the list with the filter row, a
# chip's menu, a rename, the delete confirm, the tag list behind `...`, a
# hovered row with its `...`, a row's menu, a row being renamed, and a
# row's tag picker.
param(
    [string]$Exe = 'target\release\focus.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'focus-check-tags'),
    [string]$Shots
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

cargo build --release -q -p focus -p focus-store --bins --examples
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

function Unquote([string]$s) { $s -replace '\\"', '"' -replace '\\\\', '\' }
$q = '"((?:[^"\\]|\\.)*)"'
# A field such as `popover=delete:"Deep work":3`, whose quoted names may
# hold spaces.
$field = '((?:[^\s"]|"(?:[^"\\]|\\.)*")+)'
function Read-Names([string]$list) { @([regex]::Matches($list, $q) | ForEach-Object { Unquote $_.Groups[1].Value }) }

# Each Spaces list and open Space as the report printed them, each as one
# line of text that a check compares whole.
function Read-Report([string[]]$lines) {
    $lists = [Collections.Generic.List[object]]::new()
    $spaces = [Collections.Generic.List[object]]::new()
    foreach ($line in $lines) {
        if ($line -match "^spaces-list snapshot=\d+ view=(\w+) inbox=\S+ rows=\d+ trashed=(\d+) tab=(\S+) picked=\d+ popover=$field picker=(-|$q) notice=$q empty=(-|$q) focus=$field unix-ms=\d+$") {
            $lists.Add([pscustomobject]@{
                    View = $Matches[1]; Trashed = [int]$Matches[2]; Tab = $Matches[3]; Popover = $Matches[4]
                    Picker = if ($Matches[5] -eq '-') { $null } else { Unquote $Matches[6] }; Notice = Unquote $Matches[7]
                    Empty = if ($Matches[8] -eq '-') { '' } else { Unquote $Matches[9] }; Focus = $Matches[10]
                    Tags = [Collections.Generic.List[string]]::new(); Rows = [Collections.Generic.List[string]]::new()
                    Picks = [Collections.Generic.List[string]]::new()
                })
        } elseif ($line -match "^spaces-pick ix=\d+ title=$q checked=(\w+)$") {
            $lists[$lists.Count - 1].Picks.Add("$(Unquote $Matches[1])$(if ($Matches[2] -eq 'true') { '+' })")
        } elseif ($line -match "^spaces-tag ix=\d+ name=$q picked=(\w+)$") {
            $lists[$lists.Count - 1].Tags.Add("$(Unquote $Matches[1])$(if ($Matches[2] -eq 'true') { '+' })")
        } elseif ($line -match "^spaces-row ix=\d+ title=$q star=(\w+) tags=\[(.*)\]$") {
            $lists[$lists.Count - 1].Rows.Add("$(Unquote $Matches[1])$(if ($Matches[2] -eq 'true') { '*' }) {$((Read-Names $Matches[3]) -join ',')}")
        } elseif ($line -match "^space-tags snapshot=\d+ space=$q row=(\w+) star=(\w+) picker=(-|$q) focus=$field tags=\[(.*)\] unix-ms=\d+$") {
            $spaces.Add([pscustomobject]@{
                    Space = Unquote $Matches[1]; Row = $Matches[2]; Star = $Matches[3]
                    Picker = if ($Matches[4] -eq '-') { $null } else { Unquote $Matches[5] }; Focus = $Matches[6]
                    Tags = (Read-Names $Matches[7]) -join ','; Picks = [Collections.Generic.List[string]]::new()
                })
        } elseif ($line -match "^tag-pick ix=\d+ title=$q checked=(\w+)$") {
            $spaces[$spaces.Count - 1].Picks.Add("$(Unquote $Matches[1])$(if ($Matches[2] -eq 'true') { '+' })")
        } elseif ($line -like 'spaces-*' -or $line -like 'space-tags *' -or $line -like 'tag-pick *') {
            throw "a report line the check can't read: $line"
        }
    }
    [pscustomobject]@{ Lists = $lists.ToArray(); Spaces = $spaces.ToArray(); Steps = @($lines | Where-Object { $_ -like 'replay step=*' }) }
}
function Show-List($l) {
    if (-not $l) { return '(none)' }
    $text = "$($l.View) tab=$($l.Tab) tags=[$($l.Tags -join ', ')] rows=[$($l.Rows -join ' | ')]"
    if ($l.Empty) { $text += " empty=[$($l.Empty)]" }
    if ($l.Popover -ne '-') { $text += " popover=$($l.Popover)" }
    if ($null -ne $l.Picker) { $text += " picker=[$($l.Picker)] picks=[$($l.Picks -join ', ')]" }
    if ($l.Notice) { $text += " notice=[$($l.Notice)]" }
    "$text focus=$($l.Focus)"
}
function Show-Space($s) {
    if (-not $s) { return '(none)' }
    $text = "$($s.Space) row=$($s.Row) star=$($s.Star) tags=[$($s.Tags)]"
    if ($null -ne $s.Picker) { $text += " picker=[$($s.Picker)] picks=[$($s.Picks -join ', ')]" }
    "$text focus=$($s.Focus)"
}
# The first list or open Space whose line is `$want`, so the checks name
# a state the page reached and don't count frames.
function Find-List($run, [string]$want) { @($run.Lists | Where-Object { (Show-List $_) -ceq $want })[0] }
function Find-Space($run, [string]$want) { @($run.Spaces | Where-Object { (Show-Space $_) -ceq $want })[0] }
function Has-List($run, [string]$want) { $null -ne (Find-List $run $want) }
function Has-Space($run, [string]$want) { $null -ne (Find-Space $run $want) }
# Whether the run reached each state in turn, the first at some point and
# each next one after the one before it.
function In-Turn([string[]]$all, [string[]]$want) {
    $at = -1
    foreach ($w in $want) {
        $next = -1
        for ($i = $at + 1; $i -lt $all.Count; $i++) { if ($all[$i] -ceq $w) { $next = $i; break } }
        if ($next -lt 0) { return $false }
        $at = $next
    }
    $true
}
function After($run, [string[]]$want) { In-Turn @($run.Lists | ForEach-Object { Show-List $_ }) $want }
function After-Space($run, [string[]]$want) { In-Turn @($run.Spaces | ForEach-Object { Show-Space $_ }) $want }
# The lists where the run reached these states one right after another, or
# $null, so a check names the change one step made and not a state a later
# step reached again.
function Back-To-Back($run, [string[]]$want) {
    $all = @($run.Lists)
    for ($i = 0; $i + $want.Count -le $all.Count; $i++) {
        $k = 0
        while ($k -lt $want.Count -and (Show-List $all[$i + $k]) -ceq $want[$k]) { $k++ }
        if ($k -eq $want.Count) { return , @($all[$i..($i + $k - 1)]) }
    }
    $null
}

function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 120, [int]$quitAfter = 300) {
    $t = 0
    $timed = foreach ($s in $steps) {
        if ($s.Contains('pause')) { $t += $s.pause; continue }
        $s.at = $t; $t += $gap; $s
    }
    if ($quitAfter -ge 0) { $timed = @($timed) + @{ at = $t - $gap + $quitAfter; quit = $true } }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
    $path
}

function Start-Focus([string]$dir, [string]$replay, [string[]]$Extra = @()) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-focus') + $Extra) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.UseShellExecute = $false
    [Diagnostics.Process]::Start($psi)
}

# Launches with a replay that ends in quit. Returns the parsed report, or
# with -Failing the exit code and the reason of a replay that must fail.
function Invoke-Focus([string]$dir, [string]$replay, [switch]$Failing) {
    $p = Start-Focus $dir $replay
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(90000)) { throw "focus did not quit after $replay" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($Failing) { return [pscustomobject]@{ Code = $p.ExitCode; Reason = $stderr.Result.Trim() } }
    if ($p.ExitCode -ne 0 -or $stderr.Result.Trim()) { throw "focus exited $($p.ExitCode) after ${replay}: $($stderr.Result)" }
    Read-Report @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

function New-Data([string]$name, [string]$from) {
    $dir = Join-Path $Data $name
    if ($from) { Copy-Item -Recurse (Join-Path $Data $from) $dir } else { New-Item -ItemType Directory -Force $dir | Out-Null }
    $dir
}
# check_db's line, with the rows of the tag tables, which the next load
# would tidy if a removal never reached the file.
function Get-Db([string]$dir) { & "$examples\check_db.exe" $dir tag space_tag }
function Clean([int]$tags, [int]$carried) { "integrity=ok foreign-key-problems=0 task-problems=0 tag=$tags space_tag=$carried" }

function Click([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth } }
function RightClick([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth; button = 'right' } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Scroll([string]$probe, [int]$nth, [double]$notches) { @{ scroll = $probe; nth = $nth; notches = $notches } }
function Key([string]$key) { @{ key = $key } }
function Release([string]$key) { @{ release = $key } }
function Press([string]$key) { (Key $key), (Release $key) }
function Text([string]$text) { @{ text = $text } }
function Pause([int]$ms) { @{ pause = $ms } }
function Advance([string]$by) { @{ advance = $by } }
function Ran($run, [object[]]$steps) { $run.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1 }
function New-Space([string]$title) { (Key 'ctrl-2'), (Wait 'new-pages'), (Click 'new-pages'), (Wait 'space-add-tag'), (Text $title) }
function Typed([string]$text) { (Text $text), (Wait 'tag-picker-typed' $text.Length) }
function Add-Tag([string]$name) { Typed $name; Key 'enter' }

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null

# Three Spaces tagged from their tag rows. Alpha is made 15 days back and
# gets two new tags. Beta reuses one typed in capitals. Gamma finds two by
# a partial name, takes one off in the picker, and gets a new one that its
# x takes off again. Beta is opened again last, so Recent and Favorites
# list it before Gamma, which All lists first.
$made = New-Data 'made'
$steps = @(
    Wait 'new-pages'; Key 'ctrl-2'; Wait 'spaces-tab' 2; Click 'spaces-tab' 2; Pause 200; Click 'spaces-tab' 0
    Advance '-15d'
    New-Space 'Alpha'; Click 'space-add-tag'; Wait 'tag-picker-field'; Add-Tag 'Work'; Add-Tag 'home'; Key 'escape'; Pause 200
    Advance '15d'
    Key 'ctrl-2'; Wait 'spaces-tab' 2; Click 'spaces-tab' 2; Pause 200; Click 'spaces-tab' 0
    New-Space 'Beta'; Click 'space-add-tag'; Wait 'tag-picker-field'; Add-Tag 'WORK'; Key 'escape'
    Click 'space-star'; Pause 200
    New-Space 'Gamma'; Click 'space-add-tag'; Wait 'tag-picker-field'
    Add-Tag 'ho'; Add-Tag 'wo'; Typed 'wo'; Key 'down'; Key 'enter'; Add-Tag 'Errands'; Key 'escape'; Pause 200
    Click 'space-untag' 0; Pause 200
    Key 'ctrl-2'; Wait 'row-star' 0; Click 'row-star' 0; Pause 200
    Click 'space-row' 1; Wait 'space-add-tag'; Key 'ctrl-2'; Wait 'spaces-tab' 2
    Click 'spaces-tab' 2; Pause 200; Click 'spaces-tab' 1; Pause 200; Click 'spaces-tab' 0; Pause 200
    Click 'filter-tag' 0; Pause 200; Click 'filter-tag' 1; Pause 200; Click 'filter-tag' 0; Pause 200; Click 'filter-tag' 0; Pause 200
    Click 'spaces-tab' 2; Pause 200; Click 'filter-clear'; Pause 200; Click 'spaces-tab' 0; Pause 200
    Advance '15d'; Click 'filter-tag' 0; Pause 200; Click 'spaces-tab' 1; Pause 200
)
$run = Invoke-Focus $made (Save-Replay 'made' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
"  Lists, change by change:"; $run.Lists | ForEach-Object { "    $(Show-List $_)" }
"  Open Spaces, change by change:"; $run.Spaces | ForEach-Object { "    $(Show-Space $_)" }

Check (Has-List $run 'spaces tab=favorites tags=[] rows=[] empty=[No Spaces yet. Create one above.] focus=tab:favorites') 'with no Space at all, Favorites says there are none yet, as All does'
Check (Has-List $run 'spaces tab=favorites tags=[home, Work] rows=[] empty=[No favorites yet. Star a Space to add it here.] focus=tab:favorites') 'with no Space starred, Favorites says how to add one'
Check (Has-Space $run "Alpha row=true star=false tags=[] picker=[Work] picks=[Create tag ${lq}Work${rq}] focus=picker") "with no tags, typing a name offers to create it ($(Show-Space ($run.Spaces | Where-Object { $_.Picker -eq 'Work' } | Select-Object -First 1)))"
Check (Has-Space $run 'Alpha row=true star=false tags=[home,Work] picker=[] picks=[home+, Work+] focus=picker') 'Enter makes each tag, puts it on the Space, empties the field, and lists it checked'
Check (Has-Space $run 'Alpha row=true star=false tags=[home,Work] focus=editor') 'Escape closes a picker the mouse opened and gives the keys to the editor'
Check (Has-Space $run 'Beta row=true star=false tags=[] picker=[WORK] picks=[Work] focus=picker') 'typed in capitals, the existing tag is the first row and nothing offers to create a second one'
Check (Has-Space $run 'Beta row=true star=false tags=[Work] focus=editor') 'Enter puts the existing tag on the Space, with its name as first typed'
Check (Has-Space $run 'Beta row=true star=true tags=[Work] focus=editor') 'a click on the star stars the Space and leaves the keys with the editor'
Check (Has-Space $run "Gamma row=true star=false tags=[] picker=[ho] picks=[home, Create tag ${lq}ho${rq}] focus=picker") 'a partial name lists the tag that holds it first and the row that creates it last'
Check (After-Space $run @("Gamma row=true star=false tags=[home] picker=[wo] picks=[Work, Create tag ${lq}wo${rq}] focus=picker", "Gamma row=true star=false tags=[home,Work] picker=[] picks=[home+, Work+] focus=picker")) 'Enter on the partial adds the tag it found'
Check (Has-Space $run "Gamma row=true star=false tags=[home,Work] picker=[wo] picks=[Create tag ${lq}wo${rq}, Work+] focus=picker") 'with every match already on the Space, the row that creates the text comes first, for Enter'
Check (After-Space $run @("Gamma row=true star=false tags=[home,Work] picker=[wo] picks=[Create tag ${lq}wo${rq}, Work+] focus=picker", 'Gamma row=true star=false tags=[home] picker=[] picks=[home+, Work] focus=picker')) 'picking a checked tag takes it off the Space'
Check (Has-Space $run "Gamma row=true star=false tags=[home] picker=[Errands] picks=[Create tag ${lq}Errands${rq}] focus=picker") 'a name no tag holds offers only to create it'
Check (Has-Space $run 'Gamma row=true star=false tags=[Errands,home] focus=editor') 'and Enter creates it'
Check (After-Space $run @('Gamma row=true star=false tags=[Errands,home] focus=editor', 'Gamma row=true star=false tags=[home] focus=editor')) 'the x takes the tag off, and the keys stay with the editor'
Check (Has-List $run 'spaces tab=all tags=[home, Work] rows=[Gamma* {home} | Beta* {Work} | Alpha {home,Work}] focus=list') 'All lists the Spaces newest first with each row''s tags and star, a click on a row''s star starred it without opening it, and Errands, on no Space, is gone from the filter row'
Check (Has-List $run 'spaces tab=favorites tags=[home, Work] rows=[Beta* {Work} | Gamma* {home}] focus=tab:favorites') 'Favorites lists the starred Spaces, the one used last first'
Check (Has-List $run 'spaces tab=recent tags=[home, Work] rows=[Beta* {Work} | Gamma* {home}] focus=tab:recent') 'Recent lists the Spaces used in the last 14 days, the one used last first, without Alpha, used 15 days ago'
Check (Has-List $run 'spaces tab=all tags=[home+, Work] rows=[Gamma* {home} | Alpha {home,Work}] focus=tag:"home"') 'a picked tag narrows All to the Spaces that carry it'
Check (Has-List $run 'spaces tab=all tags=[home+, Work+] rows=[Alpha {home,Work}] focus=tag:"Work"') 'two picked tags keep only the Spaces that carry both'
Check (Has-List $run 'spaces tab=all tags=[home, Work+] rows=[Beta* {Work} | Alpha {Work,home}] focus=tag:"home"') 'a row shows its picked tags before the others'
Check (Has-List $run 'spaces tab=favorites tags=[home+, Work+] rows=[] empty=[No Spaces here carry every picked tag.] focus=tab:favorites') 'a filter that matches nothing says so'
Check (After $run @('spaces tab=favorites tags=[home+, Work+] rows=[] empty=[No Spaces here carry every picked tag.] focus=tab:favorites', 'spaces tab=favorites tags=[home, Work] rows=[Beta* {Work} | Gamma* {home}] focus=list')) 'Clear the picked tags brings the tab''s Spaces back'
Check (Has-List $run 'spaces tab=recent tags=[home+, Work] rows=[] empty=[No Spaces used in the last 14 days.] focus=tab:recent') '15 days on, Recent says nothing was used lately, not that the picked tag matches nothing'
Check ((Get-Db $made) -eq (Clean 2 4)) "the database is clean and holds two tags on four Spaces' rows ($(Get-Db $made))"

# A restart shows the same tags, stars, and order, with the filter back at
# All and nothing picked.
$run = Invoke-Focus $made (Save-Replay 'made-again' @(Wait 'filter-tag' 1; Pause 200; Click 'spaces-tab' 2; Pause 200; Click 'spaces-tab' 1; Pause 200))
Check ((Show-List $run.Lists[0]) -ceq 'spaces tab=all tags=[home, Work] rows=[Gamma* {home} | Beta* {Work} | Alpha {home,Work}] focus=list') "after a restart the list has the same tags, stars, and order ($(Show-List $run.Lists[0]))"
Check (Has-List $run 'spaces tab=favorites tags=[home, Work] rows=[Beta* {Work} | Gamma* {home}] focus=tab:favorites') 'and Favorites the same starred Spaces in the same order'
Check (Has-List $run 'spaces tab=recent tags=[home, Work] rows=[Beta* {Work} | Gamma* {home}] focus=tab:recent') 'and Recent the same Spaces, still without Alpha'

# A second click on + Tag or on ... closes what the first opened, and a
# third opens it again.
$toggle = New-Data 'toggle' 'made'
$steps = @(Wait 'filter-manage'; Click 'filter-manage'; Wait 'manage-delete' 0; Pause 200; Click 'filter-manage'; Pause 300)
$run = Invoke-Focus $toggle (Save-Replay 'toggle-manage' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
Check ((Has-List $run 'spaces tab=all tags=[home, Work] rows=[Gamma* {home} | Beta* {Work} | Alpha {home,Work}] popover=manage focus=manage-rename:"home"') -and $run.Lists[-1].Popover -eq '-') "a second click on ... closes the tag list and nothing opens it again (last: $(Show-List $run.Lists[-1]))"
$steps = @(Wait 'space-row' 2; Click 'space-row' 2; Wait 'space-add-tag'; Click 'space-add-tag'; Wait 'tag-picker-field'; Pause 200
    Click 'space-add-tag'; Pause 300; Click 'space-add-tag'; Wait 'tag-picker-field'; Pause 200)
$run = Invoke-Focus $toggle (Save-Replay 'toggle-picker' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
"  Open Spaces, change by change:"; $run.Spaces | ForEach-Object { "    $(Show-Space $_)" }
$open = 'Alpha row=true star=false tags=[home,Work] picker=[] picks=[home+, Work+] focus=picker'
Check (After-Space $run @($open, 'Alpha row=true star=false tags=[home,Work] focus=editor', $open)) 'a second click on + Tag closes the picker and gives the keys to the editor, and a third opens it again'

# The keys: Shift+Tab from the editor to the tag row, Enter on + Tag, a
# new tag, Escape back to + Tag, Shift+Tab across the chips' x, Escape to
# the editor, a click on the star keeping the keys there, and the Inbox.
$keys = New-Data 'keys' 'made'
$steps = @(
    Wait 'space-row' 2; Click 'space-row' 2; Wait 'space-add-tag'; Pause 200
    Key 'shift-tab'; Pause 100; Press 'enter'; Wait 'tag-picker-field'; Add-Tag 'Kbd'; Key 'escape'; Pause 200
    Key 'shift-tab'; Pause 100; Key 'shift-tab'; Pause 100; Press 'enter'; Pause 200
    Key 'escape'; Pause 200; Click 'space-star'; Pause 200
    Key 'ctrl-2'; Wait 'inbox-row'; Click 'inbox-row'; Wait 'inbox-title'; Pause 200
)
$run = Invoke-Focus $keys (Save-Replay 'keys' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
"  Open Spaces, change by change:"; $run.Spaces | ForEach-Object { "    $(Show-Space $_)" }
Check (Has-Space $run 'Alpha row=true star=false tags=[home,Work] focus=add-tag') 'Shift+Tab in the editor gives the keys to + Tag'
Check (Has-Space $run 'Alpha row=true star=false tags=[home,Work] picker=[] picks=[home+, Work+] focus=picker') 'Enter on + Tag opens the picker with its field focused'
Check (Has-Space $run 'Alpha row=true star=false tags=[home,Kbd,Work] focus=add-tag') 'Escape closes a picker a key opened and gives the keys back to + Tag'
Check (Has-Space $run 'Alpha row=true star=false tags=[home,Kbd,Work] focus=untag:"Kbd"') 'Shift+Tab walks back over each chip''s x'
Check (After-Space $run @('Alpha row=true star=false tags=[home,Kbd,Work] focus=untag:"Kbd"', 'Alpha row=true star=false tags=[home,Work] focus=add-tag')) 'Enter on an x takes that tag off and gives the keys to + Tag'
Check (Has-Space $run 'Alpha row=true star=true tags=[home,Work] focus=editor') 'Escape gives the keys to the editor, and a click on the star leaves them there'
$inbox = @($run.Spaces | Where-Object Space -eq 'Inbox')
Check ($inbox.Count -ge 1 -and @($inbox | Where-Object { $_.Row -ne 'false' -or $_.Star -ne 'false' -or $_.Tags }).Count -eq 0) "the open Inbox shows no tag row and no star ($(Show-Space $inbox[0]))"
$failed = Invoke-Focus $keys (Save-Replay 'inbox-star' @(Wait 'inbox-title'; Click 'space-star')) -Failing
Check ($failed.Code -eq 3 -and $failed.Reason -match 'space-star 0 has not painted') "the open Inbox has no star to click (exit $($failed.Code): $($failed.Reason))"
$failed = Invoke-Focus $keys (Save-Replay 'inbox-tag' @(Wait 'inbox-title'; Click 'space-add-tag')) -Failing
Check ($failed.Code -eq 3 -and $failed.Reason -match 'space-add-tag 0 has not painted') "and no + Tag (exit $($failed.Code): $($failed.Reason))"

# Rename to a name with a space, a rename that merges, a rename cancelled,
# and delete after a confirm, by the mouse and by the keys. Tags sort by
# name: home, then Work, which becomes Deep work and sorts first.
$names = New-Data 'names' 'made'
$steps = @(
    Wait 'filter-tag' 1; RightClick 'filter-tag' 1; Wait 'tag-menu-rename'; Pause 200; Click 'tag-menu-rename'; Wait 'tag-rename-field'
    Key 'ctrl-a'; Text 'Deep work'; Key 'enter'; Pause 300
    Click 'filter-tag' 1; Pause 200
    RightClick 'filter-tag' 1; Wait 'tag-menu-rename'; Click 'tag-menu-rename'; Wait 'tag-rename-field'; Key 'ctrl-a'; Text 'zzz'; Pause 200; Key 'escape'; Pause 300
    Key 'f2'; Wait 'tag-rename-field'; Key 'ctrl-a'; Text '   '; Key 'enter'; Pause 200; Key 'ctrl-a'; Text 'deep work'; Key 'enter'; Pause 300
    Click 'filter-manage'; Wait 'manage-delete' 0; Pause 200; Click 'manage-delete' 0; Wait 'delete-keep'; Pause 200; Click 'delete-keep'; Pause 300
    Key 'delete'; Wait 'delete-keep'; Pause 200; Press 'enter'; Pause 300
    Key 'delete'; Wait 'delete-confirm'; Pause 200; Key 'tab'; Pause 200; Press 'enter'; Pause 300
)
$run = Invoke-Focus $names (Save-Replay 'names' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
"  Lists, change by change:"; $run.Lists | ForEach-Object { "    $(Show-List $_)" }
Check (Has-List $run 'spaces tab=all tags=[home, Work] rows=[Gamma* {home} | Beta* {Work} | Alpha {home,Work}] popover=menu:"Work" focus=menu-rename') 'a right-click on a chip opens its menu with the keys on Rename'
Check (Has-List $run 'spaces tab=all tags=[Deep work, home] rows=[Gamma* {home} | Beta* {Deep work} | Alpha {Deep work,home}] focus=tag:"Deep work"') 'Enter in the field renames the tag on every Space that carries it, and the keys go to its chip'
Check (Has-List $run 'spaces tab=all tags=[Deep work, home+] rows=[Gamma* {home} | Alpha {home,Deep work}] focus=tag:"home"') 'a click on a chip picks its tag and gives the chip the keys'
Check (After $run @('spaces tab=all tags=[Deep work, home+] rows=[Gamma* {home} | Alpha {home,Deep work}] popover=rename:"home" focus=rename', 'spaces tab=all tags=[Deep work, home+] rows=[Gamma* {home} | Alpha {home,Deep work}] focus=tag:"home"')) 'Escape in the field leaves the name as it was, and the keys go back to the chip'
Check (Has-List $run 'spaces tab=all tags=[Deep work, home+] rows=[Gamma* {home} | Alpha {home,Deep work}] popover=rename:"home" notice=[A tag needs a name.] focus=rename') 'F2 on the chip renames it, and a blank name keeps the field open and says why'
$all = 'spaces tab=all tags=[deep work+] rows=[Gamma* {deep work} | Beta* {deep work} | Alpha {deep work}]'
Check (Has-List $run "$all notice=[Merged ${lq}home${rq} into ${lq}deep work${rq}.] focus=tag:`"deep work`"") "renaming home to another tag's name merges the two: every Space carries the survivor, named as typed, the picked chip follows it, and the line says what merged"
$asked = "$all popover=delete:`"deep work`":3 focus=confirm-keep"
$kept = "$all focus=tag:`"deep work`""
Check (Has-List $run $asked) 'Delete in the tag list asks first, naming how many Spaces carry the tag, with the keys on Cancel'
Check (After $run @($asked, $kept)) 'Cancel keeps the tag and gives the keys to its chip'
Check (After $run @($asked, $kept, $asked, $kept)) 'the Delete key on a chip asks the same, and Enter there cancels'
$deleted = "spaces tab=all tags=[] rows=[Gamma* {} | Beta* {} | Alpha {}] notice=[Deleted the tag ${lq}deep work${rq}.] focus=list"
Check (After $run @($asked, "$all popover=delete:`"deep work`":3 focus=confirm-delete", $deleted)) 'Tab gives the keys to Delete, and Enter there takes the tag off every Space'
Check ((Get-Db $names) -eq (Clean 0 0)) "the database is clean and holds no tag rows ($(Get-Db $names))"
$run = Invoke-Focus $names (Save-Replay 'names-again' @(Wait 'space-row' 2; Pause 200))
Check ((Show-List $run.Lists[0]) -ceq 'spaces tab=all tags=[] rows=[Gamma* {} | Beta* {} | Alpha {}] focus=list') "after a restart no tag is left and the stars and order are the same ($(Show-List $run.Lists[0]))"

# The Trash: Beta gets a tag no other Space has and is trashed while that
# tag is picked. The Trash keeps its tags and its star, the filter row
# drops the tag, and the tag list still counts and deletes what only the
# Trash carries.
$trash = New-Data 'trash' 'made'
$steps = @(
    Wait 'space-row' 1; Click 'space-row' 1; Wait 'space-add-tag'; Click 'space-add-tag'; Wait 'tag-picker-field'; Add-Tag 'Old'; Key 'escape'
    Key 'ctrl-2'; Wait 'filter-tag' 2; Click 'filter-tag' 1; Pause 200
    Click 'space-row' 0; Wait 'space-trash'; Click 'space-trash'; Wait 'spaces-tab' 0; Pause 200
    Click 'trash-toggle'; Pause 300; Click 'trash-toggle'; Wait 'filter-manage'
    Click 'filter-manage'; Wait 'manage-delete' 2; Click 'manage-delete' 2; Wait 'delete-confirm'; Pause 200; Click 'delete-confirm'; Pause 300
    Click 'filter-manage'; Wait 'manage-delete' 1; Click 'manage-delete' 1; Wait 'delete-confirm'; Pause 200; Click 'delete-confirm'; Pause 300
    Click 'trash-toggle'; Pause 300
)
$run = Invoke-Focus $trash (Save-Replay 'trash' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
"  Lists, change by change:"; $run.Lists | ForEach-Object { "    $(Show-List $_)" }
Check (Has-List $run 'spaces tab=all tags=[home, Old+, Work] rows=[Beta* {Old,Work}] focus=tag:"Old"') 'a picked tag only Beta carries lists Beta alone'
Check (After $run @('spaces tab=all tags=[home, Old+, Work] rows=[Beta* {Old,Work}] focus=tag:"Old"', 'spaces tab=all tags=[home, Work] rows=[Gamma* {home} | Alpha {home,Work}] focus=list')) 'with Beta in the Trash its tag leaves the filter row and is no longer picked, so the list shows every Space'
$trashed = @($run.Lists | Where-Object View -eq 'trash' | ForEach-Object { Show-List $_ })
Check (@($trashed | Where-Object { $_ -clike 'trash tab=- tags=`[`] rows=`[Beta`* {Old,Work}`]*' }).Count -ge 1) "the Trash shows Beta with its tags and its star, and no filter row ($($trashed[0]))"
Check (Has-List $run 'spaces tab=all tags=[home, Work] rows=[Gamma* {home} | Alpha {home,Work}] popover=delete:"Work":2 focus=confirm-keep') 'the count a delete asks with holds the Space in the Trash'
Check (Has-List $run "spaces tab=all tags=[home] rows=[Gamma* {home} | Alpha {home}] notice=[Deleted the tag ${lq}Work${rq}.] focus=list") 'a click on Delete deletes it'
Check (Has-List $run 'spaces tab=all tags=[home, Old] rows=[Gamma* {home} | Alpha {home}] popover=delete:"Old":1 focus=confirm-keep') 'the tag list still lists a tag only the Trash carries, and its chip shows while the confirm asks'
Check (Has-List $run "spaces tab=all tags=[home] rows=[Gamma* {home} | Alpha {home}] notice=[Deleted the tag ${lq}Old${rq}.] focus=list") 'and deletes it'
Check (@($trashed | Where-Object { $_ -clike 'trash tab=- tags=`[`] rows=`[Beta`* {}`]*' }).Count -ge 1) "the Trash shows Beta, still starred, with both tags gone ($($trashed[-1]))"
Check ((Get-Db $trash) -eq (Clean 1 2)) "the database is clean and holds one tag on two Spaces' rows ($(Get-Db $trash))"

# The keys on the list: Tab from the list to the tabs and the chips, Enter
# on a tab and on a chip.
$walk = New-Data 'walk' 'made'
$steps = @(Wait 'filter-tag' 1; Pause 200; Key 'tab'; Pause 100; Key 'tab'; Pause 100; Key 'tab'; Pause 100; Key 'tab'; Pause 100; Key 'tab'; Pause 100; Press 'enter'; Pause 200
    Key 'tab'; Pause 100; Key 'tab'; Pause 100; Press 'enter'; Pause 200; Key 'tab'; Pause 100; Key 'tab'; Pause 100; Press 'enter'; Pause 300
    Key 'escape'; Pause 200)
$run = Invoke-Focus $walk (Save-Replay 'walk' $steps)
"  Lists, change by change:"; $run.Lists | ForEach-Object { "    $(Show-List $_)" }
Check (Has-List $run 'spaces tab=all tags=[home, Work] rows=[Gamma* {home} | Beta* {Work} | Alpha {home,Work}] focus=tab:all') 'Tab from the list, past Trash and the two New buttons, gives the keys to the first tab'
Check (Has-List $run 'spaces tab=recent tags=[home, Work] rows=[Beta* {Work} | Gamma* {home}] focus=tab:recent') 'Enter on a tab shows it'
Check (Has-List $run 'spaces tab=recent tags=[home+, Work] rows=[Gamma* {home}] focus=tag:"home"') 'Enter on a chip picks its tag'
Check (Has-List $run 'spaces tab=recent tags=[home+, Work] rows=[Gamma* {home}] popover=manage focus=manage-rename:"home"') 'Enter on ... opens the tag list with the keys on its first Rename'
Check (After $run @('spaces tab=recent tags=[home+, Work] rows=[Gamma* {home}] popover=manage focus=manage-rename:"home"', 'spaces tab=recent tags=[home+, Work] rows=[Gamma* {home}] focus=manage')) 'Escape closes it and gives the keys back to ...'

# A row's menu by the mouse, from a right-click and from `...`: the star
# both ways, a rename to a new title and to none, a right-click in the
# field, a rename cancelled by Escape and by a click away, tags added and
# taken off from the row's picker, a row that leaves the list as its
# picker takes off the picked tag, and Move to Trash. The Trash's rows and
# the Inbox's have no menu. Rows: Gamma 0, Beta 1, Alpha 2.
$rows = New-Data 'rows' 'made'
$steps = @(
    Wait 'space-row' 2; RightClick 'space-row' 2; Wait 'row-menu-star'
    Click 'row-menu-star'; Wait 'spaces-list-keys'
    RightClick 'space-row' 2; Wait 'row-menu-star'; Key 'escape'; Wait 'row-more-keys' 2
    Click 'row-more' 2; Wait 'row-menu-star'; Click 'row-menu-star'; Wait 'spaces-list-keys'
    RightClick 'space-row' 2; Wait 'row-menu-rename'; Click 'row-menu-rename'; Wait 'row-rename-field'; Text 'Delta'; RightClick 'row-rename-field'; Key 'enter'; Wait 'row-more-keys' 2
    Click 'row-more' 2; Wait 'row-menu-rename'; Click 'row-menu-rename'; Wait 'row-rename-field'; Key 'backspace'; Key 'enter'; Wait 'row-title' 2
    RightClick 'space-row' 0; Wait 'row-menu-rename'; Click 'row-menu-rename'; Wait 'row-rename-field'; Text 'zzz'; Key 'escape'; Wait 'row-more-keys' 0
    Click 'row-more' 1; Wait 'row-menu-rename'; Click 'row-menu-rename'; Wait 'row-rename-field'; Text 'zzz'; Click 'spaces-tab' 0; Wait 'row-title' 1
    RightClick 'space-row' 0; Wait 'row-menu-tags'; Click 'row-menu-tags'; Wait 'tag-picker-field'
    Add-Tag 'wo'; Wait 'tag-picker-typed' 0; Add-Tag 'Errands'; Wait 'tag-picker-typed' 0; Key 'escape'; Wait 'row-more-keys' 0
    Click 'row-more' 0; Wait 'row-menu-tags'; Click 'row-menu-tags'; Wait 'tag-picker-field'; Click 'tag-picker-item' 0; Wait 'filter-chips' 2; Key 'escape'; Wait 'row-more-keys' 0
    Click 'filter-tag' 1
    RightClick 'space-row' 1; Wait 'row-menu-tags'; Click 'row-menu-tags'; Wait 'tag-picker-field'; Add-Tag 'Work'; Wait 'spaces-list-keys'
    Click 'filter-tag' 1; Wait 'space-row' 2
    RightClick 'space-row' 1; Wait 'row-menu-trash'; Click 'row-menu-trash'; Wait 'spaces-list-keys'
    Click 'row-more' 0; Wait 'row-menu-trash'; Click 'row-menu-trash'; Wait 'spaces-list-keys'
    # A menu that opened would show in the next frame, which no probe waits for.
    RightClick 'inbox-row'; Pause 300
    Click 'trash-toggle'; Wait 'space-row' 1; RightClick 'space-row' 0; Pause 300; Click 'trash-toggle'; Wait 'row-more' 0
)
$run = Invoke-Focus $rows (Save-Replay 'rows' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
"  Lists, change by change:"; $run.Lists | ForEach-Object { "    $(Show-List $_) trashed=$($_.Trashed)" }
$list = 'spaces tab=all tags=[home, Work]'
$plain = "$list rows=[Gamma* {home} | Beta* {Work} | Alpha {home,Work}]"
$starred = "$list rows=[Gamma* {home} | Beta* {Work} | Alpha* {home,Work}]"
$untitled = "$list rows=[Gamma* {home} | Beta* {Work} | Untitled {home,Work}]"
$tagged = "spaces tab=all tags=[Errands, home, Work] rows=[Gamma* {Errands,home,Work} | Beta* {Work} | Untitled {home,Work}]"
Check ($null -ne (Back-To-Back $run @("$plain focus=list", "$plain popover=row-menu:`"Alpha`":rename,star,tags,export,trash,side focus=row-item:rename"))) 'a right-click on a row opens its menu, Rename, Star, Tags, Export as Markdown, Move to Trash, Open to the side in that order, with the keys on Rename'
Check ($null -ne (Back-To-Back $run @("$plain popover=row-menu:`"Alpha`":rename,star,tags,export,trash,side focus=row-item:rename", "$starred focus=list"))) 'Star stars the Space and closes the menu'
Check ($null -ne (Back-To-Back $run @("$starred focus=list", "$starred popover=row-menu:`"Alpha`":rename,unstar,tags,export,trash,side focus=row-item:rename", "$starred focus=row-more:`"Alpha`""))) 'on a starred Space the menu offers Unstar in its place, and Escape closes it and gives the keys to the row''s ...'
Check ($null -ne (Back-To-Back $run @("$starred focus=row-more:`"Alpha`"", "$starred popover=row-menu:`"Alpha`":rename,unstar,tags,export,trash,side focus=row-item:rename", "$plain focus=list"))) 'the menu from ... unstars it'
Check ($null -ne (Back-To-Back $run @("$plain focus=list", "$plain popover=row-menu:`"Alpha`":rename,star,tags,export,trash,side focus=row-item:rename", "$plain popover=row-rename:`"Alpha`" focus=rename"))) 'Rename puts a field with the keys in place of the title'
Check ($null -ne (Back-To-Back $run @("$plain popover=row-rename:`"Alpha`" focus=rename", "$list rows=[Gamma* {home} | Beta* {Work} | Delta {home,Work}] focus=row-more:`"Delta`""))) 'typing replaces the selected title, a right-click in the field leaves it open with what was typed, and Enter renames the Space and gives the keys to its ...'
Check ($null -ne (Back-To-Back $run @("$list rows=[Gamma* {home} | Beta* {Work} | Delta {home,Work}] popover=row-rename:`"Delta`" focus=rename", "$untitled focus=row-more:`"Untitled`""))) 'a rename from ... to an empty title leaves the Space untitled'
Check ($null -ne (Back-To-Back $run @("$untitled popover=row-rename:`"Gamma`" focus=rename", "$untitled focus=row-more:`"Gamma`""))) 'Escape in the field keeps the title and gives the keys back to the row''s ...'
Check ($null -ne (Back-To-Back $run @("$untitled popover=row-rename:`"Beta`" focus=rename", "$untitled focus=tab:all"))) 'a click away from the field keeps the title too'
Check ($null -ne (Back-To-Back $run @("$untitled popover=row-menu:`"Gamma`":rename,unstar,tags,export,trash,side focus=row-item:rename", "$untitled popover=row-tags:`"Gamma`" picker=[] picks=[home+, Work] focus=picker"))) 'Tags... opens the tag picker at the row, for its Space, with its tags checked'
Check ($null -ne (Back-To-Back $run @("$untitled popover=row-tags:`"Gamma`" picker=[wo] picks=[Work, Create tag ${lq}wo${rq}] focus=picker", "$list rows=[Gamma* {home,Work} | Beta* {Work} | Untitled {home,Work}] popover=row-tags:`"Gamma`" picker=[] picks=[home+, Work+] focus=picker"))) 'typing lists a matching tag the Space lacks first and the row that creates the text last, and Enter puts the tag on the row''s Space'
Check ($null -ne (Back-To-Back $run @("$list rows=[Gamma* {home,Work} | Beta* {Work} | Untitled {home,Work}] popover=row-tags:`"Gamma`" picker=[Errands] picks=[Create tag ${lq}Errands${rq}] focus=picker", "$tagged popover=row-tags:`"Gamma`" picker=[] picks=[Errands+, home+, Work+] focus=picker", "$tagged focus=row-more:`"Gamma`""))) 'a new tag made there goes on the Space and gets a chip in the filter row, and Escape closes the picker and gives the keys to the row''s ...'
Check ($null -ne (Back-To-Back $run @("$tagged popover=row-tags:`"Gamma`" picker=[] picks=[Errands+, home+, Work+] focus=picker", "$list rows=[Gamma* {home,Work} | Beta* {Work} | Untitled {home,Work}] popover=row-tags:`"Gamma`" picker=[] picks=[home+, Work+] focus=picker"))) 'picking a checked tag in the picker from ... takes it off, and its chip leaves the filter row with its last carrier'
$left = Back-To-Back $run @("spaces tab=all tags=[home, Work+] rows=[Gamma* {Work,home} | Beta* {Work} | Untitled {Work,home}] popover=row-tags:`"Beta`" picker=[Work] picks=[Work+] focus=picker", "spaces tab=all tags=[home, Work+] rows=[Gamma* {Work,home} | Untitled {Work,home}] popover=row-tags:`"Beta`" picker=[] picks=[home, Work] focus=picker", "spaces tab=all tags=[home, Work+] rows=[Gamma* {Work,home} | Untitled {Work,home}] focus=list")
Check ($null -ne $left) 'taking off the picked tag the row was listed by drops the row from the list, and the frame after it closes the row''s picker, with the keys on the list'
$trash1 = Back-To-Back $run @("$list rows=[Gamma* {home,Work} | Beta* {} | Untitled {home,Work}] popover=row-menu:`"Beta`":rename,unstar,tags,export,trash,side focus=row-item:rename", "$list rows=[Gamma* {home,Work} | Untitled {home,Work}] focus=list")
Check ($trash1 -and $trash1[0].Trashed -eq 0 -and $trash1[1].Trashed -eq 1) 'Move to Trash from the right-click menu moves the Space to the Trash, and the Trash''s count goes up'
$trash2 = Back-To-Back $run @("$list rows=[Gamma* {home,Work} | Untitled {home,Work}] popover=row-menu:`"Gamma`":rename,unstar,tags,export,trash,side focus=row-item:rename", "$list rows=[Untitled {home,Work}] focus=list")
Check ($trash2 -and $trash2[1].Trashed -eq 2) 'and from ... too'
$after = @($run.Lists | Where-Object { $_.Trashed -eq 2 })
Check ($after.Count -ge 1 -and @($after | Where-Object { $_.Popover -ne '-' }).Count -eq 0 -and @($after | Where-Object View -eq 'trash').Count -ge 1) "a right-click on the Inbox's row or on a Trash row opens no menu ($(($after | ForEach-Object { Show-List $_ }) -join ' / '))"
Check ($run.Spaces.Count -eq 0) "no menu, field, or picker of a row opened its Space ($($run.Spaces.Count) open Spaces)"
Check ((Get-Db $rows) -eq (Clean 2 4)) "the database is clean and holds two tags on four Spaces' rows ($(Get-Db $rows))"
$failed = Invoke-Focus $rows (Save-Replay 'trash-more' @(Wait 'trash-toggle'; Click 'trash-toggle'; Wait 'space-row' 1; Click 'row-more' 0)) -Failing
Check ($failed.Code -eq 3 -and $failed.Reason -match 'row-more 0 has not painted') "a Trash row has no ... (exit $($failed.Code): $($failed.Reason))"
$run = Invoke-Focus $rows (Save-Replay 'rows-again' @(Wait 'space-row' 0; Click 'trash-toggle'; Wait 'space-row' 1))
"  Lists, change by change:"; $run.Lists | ForEach-Object { "    $(Show-List $_) trashed=$($_.Trashed)" }
Check ((Show-List $run.Lists[0]) -ceq "$list rows=[Untitled {home,Work}] focus=list" -and $run.Lists[0].Trashed -eq 2) "after a restart the list keeps the rename, the star, the tags, and the Trash's count ($(Show-List $run.Lists[0]) trashed=$($run.Lists[0].Trashed))"
Check ((Show-List $run.Lists[1]) -ceq 'trash tab=- tags=[] rows=[Gamma* {home,Work} | Beta* {}] focus=list') "and the Trash holds the two trashed Spaces with their stars and tags ($(Show-List $run.Lists[1]))"

# A row's menu by the keys: Shift+Tab from the list reaches the last row's
# ..., Shift+F10 and Enter open its menu, and each item works from the keys.
$rowKeys = New-Data 'row-keys' 'made'
$steps = @(
    Wait 'row-more' 0; Key 'shift-tab'; Wait 'row-more-keys' 2
    Key 'shift-f10'; Wait 'row-menu-star'; Key 'escape'; Wait 'row-more-keys' 2
    Press 'enter'; Wait 'row-menu-star'; Key 'tab'; Press 'enter'; Wait 'row-more-keys' 2
    Press 'enter'; Wait 'row-menu-star'; Key 'tab'; Key 'tab'; Press 'enter'; Wait 'tag-picker-field'; Add-Tag 'Kbd'; Wait 'tag-picker-typed' 0; Key 'escape'; Wait 'row-more-keys' 2
    Press 'enter'; Wait 'row-menu-star'; Press 'enter'; Wait 'row-rename-field'; Text 'Kappa'; Key 'enter'; Wait 'row-more-keys' 2
    Press 'enter'; Wait 'row-menu-star'; Key 'tab'; Key 'tab'; Key 'tab'; Key 'tab'; Press 'enter'; Wait 'spaces-list-keys'
    Key 'shift-tab'; Wait 'row-more-keys' 1
)
$run = Invoke-Focus $rowKeys (Save-Replay 'row-keys' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
"  Lists, change by change:"; $run.Lists | ForEach-Object { "    $(Show-List $_) trashed=$($_.Trashed)" }
$kbd = 'spaces tab=all tags=[home, Kbd, Work]'
Check ($null -ne (Back-To-Back $run @("$plain focus=list", "$plain focus=row-more:`"Alpha`"", "$plain popover=row-menu:`"Alpha`":rename,star,tags,export,trash,side focus=row-item:rename", "$plain focus=row-more:`"Alpha`""))) 'Shift+Tab from the list reaches the last row''s ..., Shift+F10 on it opens the row''s menu, and Escape gives the keys back to it'
Check ($null -ne (Back-To-Back $run @("$plain focus=row-more:`"Alpha`"", "$plain popover=row-menu:`"Alpha`":rename,star,tags,export,trash,side focus=row-item:rename", "$plain popover=row-menu:`"Alpha`":rename,star,tags,export,trash,side focus=row-item:star", "$starred focus=row-more:`"Alpha`""))) 'Enter on it opens the menu too, and Enter on Star stars the Space and gives the keys back to ...'
$opened = Back-To-Back $run @("$starred popover=row-menu:`"Alpha`":rename,unstar,tags,export,trash,side focus=row-item:tags", "$starred popover=row-tags:`"Alpha`" picker=[] picks=[home+, Work+] focus=picker")
$created = Back-To-Back $run @("$starred popover=row-tags:`"Alpha`" picker=[Kbd] picks=[Create tag ${lq}Kbd${rq}] focus=picker", "$kbd rows=[Gamma* {home} | Beta* {Work} | Alpha* {home,Kbd,Work}] popover=row-tags:`"Alpha`" picker=[] picks=[home+, Kbd+, Work+] focus=picker", "$kbd rows=[Gamma* {home} | Beta* {Work} | Alpha* {home,Kbd,Work}] focus=row-more:`"Alpha`"")
Check ($opened -and $created) 'Enter on Tags... opens the picker, a tag made there goes on the Space, and Escape gives the keys back to ...'
Check ($null -ne (Back-To-Back $run @("$kbd rows=[Gamma* {home} | Beta* {Work} | Alpha* {home,Kbd,Work}] popover=row-rename:`"Alpha`" focus=rename", "$kbd rows=[Gamma* {home} | Beta* {Work} | Kappa* {home,Kbd,Work}] focus=row-more:`"Kappa`""))) 'Enter on Rename opens the field, and Enter there renames the Space'
$gone = Back-To-Back $run @("$kbd rows=[Gamma* {home} | Beta* {Work} | Kappa* {home,Kbd,Work}] popover=row-menu:`"Kappa`":rename,unstar,tags,export,trash,side focus=row-item:trash", "$list rows=[Gamma* {home} | Beta* {Work}] focus=list", "$list rows=[Gamma* {home} | Beta* {Work}] focus=row-more:`"Beta`"")
Check ($gone -and $gone[1].Trashed -eq 1) 'Enter on Move to Trash trashes it, its Kbd tag leaves the filter row with it, and the list has the keys, so Shift+Tab reaches the last row''s ...'
Check ($run.Spaces.Count -eq 0) "no key on a row's menu opened its Space ($($run.Spaces.Count) open Spaces)"

# A row's menu in Recent and in Favorites, whose rows a rename moves and an
# Unstar takes out: the keys follow a renamed row to the top of Recent, and
# go to the list when Unstar, by the keys or the mouse, takes the row out
# of Favorites.
$rowTabs = New-Data 'row-tabs' 'made'
$steps = @(
    Wait 'spaces-tab' 1; Click 'spaces-tab' 1; Wait 'spaces-tab-selected' 1
    RightClick 'space-row' 1; Wait 'row-menu-rename'; Click 'row-menu-rename'; Wait 'row-rename-field'; Text 'Omega'; Key 'enter'; Wait 'row-more-keys' 0
    Click 'spaces-tab' 2; Wait 'spaces-tab-selected' 2
    Click 'row-more' 1; Wait 'row-menu-star'; Key 'escape'; Wait 'row-more-keys' 1
    Key 'shift-f10'; Wait 'row-menu-star'; Key 'tab'; Press 'enter'; Wait 'spaces-list-keys'
    Key 'shift-tab'; Wait 'row-more-keys' 0
    RightClick 'space-row' 0; Wait 'row-menu-star'; Click 'row-menu-star'; Wait 'spaces-list-keys'
    Key 'tab'; Key 'tab'; Key 'tab'; Key 'tab'
)
$run = Invoke-Focus $rowTabs (Save-Replay 'row-tabs' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
"  Lists, change by change:"; $run.Lists | ForEach-Object { "    $(Show-List $_) trashed=$($_.Trashed)" }
Check ($null -ne (Back-To-Back $run @('spaces tab=recent tags=[home, Work] rows=[Beta* {Work} | Gamma* {home}] popover=row-rename:"Gamma" focus=rename', 'spaces tab=recent tags=[home, Work] rows=[Omega* {home} | Beta* {Work}] focus=row-more:"Omega"'))) 'a rename from a row''s menu in Recent moves the row to the top, and its ... there has the keys'
Check ($null -ne (Back-To-Back $run @('spaces tab=favorites tags=[home, Work] rows=[Omega* {home} | Beta* {Work}] popover=row-menu:"Beta":rename,unstar,tags,export,trash,side focus=row-item:star', 'spaces tab=favorites tags=[home, Work] rows=[Omega* {home}] focus=list', 'spaces tab=favorites tags=[home, Work] rows=[Omega* {home}] focus=row-more:"Omega"'))) 'in Favorites, Enter on Unstar takes the row out and gives the keys to the list, so Shift+Tab reaches the last row''s ...'
Check (($null -ne (Back-To-Back $run @('spaces tab=favorites tags=[home, Work] rows=[Omega* {home}] popover=row-menu:"Omega":rename,unstar,tags,export,trash,side focus=row-item:rename', 'spaces tab=favorites tags=[home, Work] rows=[] empty=[No favorites yet. Star a Space to add it here.] focus=list'))) -and (After $run @('spaces tab=favorites tags=[home, Work] rows=[] empty=[No favorites yet. Star a Space to add it here.] focus=list', 'spaces tab=favorites tags=[home, Work] rows=[] empty=[No favorites yet. Star a Space to add it here.] focus=tab:all'))) 'and a click on Unstar does the same, so Tab past Trash and the two New buttons reaches the first tab'

# A row's popover, or its ... with the keys, closes when the row scrolls out
# of view, and gives the keys to the list.
$long = Join-Path $Data 'long'
& "$examples\seed.exe" $long 20 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
$steps = @(
    Key 'ctrl-2'; Wait 'space-row' 0
    RightClick 'space-row' 0; Wait 'row-menu-star'; Scroll 'space-row' 1 4; Wait 'spaces-list-keys'
    Scroll 'space-row' 8 -4; Wait 'space-row' 0
    RightClick 'space-row' 0; Wait 'row-menu-rename'; Click 'row-menu-rename'; Wait 'row-rename-field'; Text 'zzz'; Scroll 'space-row' 1 4; Wait 'spaces-list-keys'
    Scroll 'space-row' 8 -4; Wait 'space-row' 0
    Click 'row-more' 0; Wait 'row-menu-star'; Key 'escape'; Wait 'row-more-keys' 0; Scroll 'space-row' 1 4; Wait 'spaces-list-keys'
    Key 'tab'; Key 'tab'; Key 'tab'; Key 'tab'
)
$run = Invoke-Focus $long (Save-Replay 'long' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
"  Lists, change by change:"; $run.Lists | ForEach-Object { "    $($_.Popover) focus=$($_.Focus)" }
$seeded = "spaces tab=all tags=[] rows=[$((20..1 | ForEach-Object { "Seeded Space $_ {}" }) -join ' | ')]"
Check ($null -ne (Back-To-Back $run @("$seeded popover=row-menu:`"Seeded Space 20`":rename,star,tags,export,trash,side focus=row-item:rename", "$seeded focus=list"))) 'a row''s menu closes when a wheel scrolls its row out of view, and the list has the keys'
Check ($null -ne (Back-To-Back $run @("$seeded popover=row-rename:`"Seeded Space 20`" focus=rename", "$seeded focus=list"))) 'so does its rename field, and the title stays'
Check (($null -ne (Back-To-Back $run @("$seeded focus=row-more:`"Seeded Space 20`"", "$seeded focus=list"))) -and (After $run @("$seeded focus=list", "$seeded focus=tab:all"))) 'and its ... gives the keys to the list, so Tab past Trash and the two New buttons reaches the first tab'

if ($Shots) {
    . "$PSScriptRoot\win.ps1"
    New-Item -ItemType Directory -Force $Shots | Out-Null
    function Save-Shot([string]$name, [string]$theme, [object[]]$shotSteps) {
        $dir = New-Data "shot-$theme-$name" 'made'
        $replay = Save-Replay "shot-$theme-$name" $shotSteps -gap 80 -quitAfter 6000
        $p = Start-Focus $dir $replay @('--theme', $theme)
        try {
            $h = Wait-Window -ProcessId $p.Id
            Start-Sleep -Milliseconds (2500 + 80 * @($shotSteps).Count)
            Save-WindowShot $h (Join-Path $Shots "$name-$theme.png")
        } finally {
            if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
        }
    }
    foreach ($theme in 'light', 'dark') {
        Save-Shot 'tags-list' $theme @(Wait 'filter-tag' 1; Click 'filter-tag' 0)
        Save-Shot 'tags-open' $theme @(Wait 'space-row' 2; Click 'space-row' 2; Wait 'space-add-tag')
        Save-Shot 'tags-picker' $theme @(Wait 'space-row' 0; Click 'space-row' 0; Wait 'space-add-tag'; Click 'space-add-tag'; Wait 'tag-picker-field'; Text 'wo')
        Save-Shot 'tags-menu' $theme @(Wait 'filter-tag' 1; RightClick 'filter-tag' 1)
        Save-Shot 'tags-rename' $theme @(Wait 'filter-tag' 1; Key 'tab'; Key 'tab'; Key 'tab'; Key 'tab'; Key 'f2')
        Save-Shot 'tags-delete' $theme @(Wait 'filter-tag' 1; Key 'tab'; Key 'tab'; Key 'tab'; Key 'tab'; Key 'delete')
        Save-Shot 'tags-manage' $theme @(Wait 'filter-manage'; Click 'filter-manage')
        Save-Shot 'row-hover' $theme @(Wait 'space-row' 1; @{ hover = 'space-row'; nth = 1 })
        Save-Shot 'row-menu' $theme @(Wait 'space-row' 2; RightClick 'space-row' 2)
        Save-Shot 'row-rename' $theme @(Wait 'space-row' 2; RightClick 'space-row' 2; Wait 'row-menu-rename'; Click 'row-menu-rename')
        Save-Shot 'row-tags' $theme @(Wait 'space-row' 2; Click 'row-more' 2; Wait 'row-menu-tags'; Click 'row-menu-tags'; Wait 'tag-picker-field'; Text 'wo')
    }
    "screenshots: $Shots"
}

if ($script:failures -gt 0) { "check-tags failed: $script:failures of $($script:passes + $script:failures) checks"; exit 1 }
"check-tags passed: $script:passes checks"
