# The smoke check of tabs and the two panes, in the running app, on the
# main path: five notes opened from the list into tabs, a tab moved by
# Ctrl+Shift+Page Up, closed by its x and by Ctrl+W and both brought back
# by Ctrl+Shift+T, and the new tab page by Ctrl+T. Split then goes
# on, off, and on by Ctrl+\, a click and F6 move the keys between the
# panes, and every drag of the demo's Dragging tabs board runs through the
# replay's drag step: a tab onto the right pane, the left pane's tab onto
# the right one to swap, a tab along the strip, a tab onto the page's right
# part and onto the rest, and a notes-bar row onto a pane. A tab's Open
# beside and Move to the other pane and a row's Open beside are their
# keyboard ways. The Tasks page keeps the split, a note zooms, and the
# divider drags. A restart then finds the same tabs, both panes, the keys
# in the pane you were in, and each note at its zoom. Last, one quick
# measured run switches between two open 20-page note pages by Ctrl+Tab
# and prints how long each switch took to draw; build mode prints it and
# checks no time.
# A second run, in a 1280 x 800 window on fresh data: the notes bar
# starts folded, F2, a click on the heading, and the `...` menu's Rename
# each turn the name into the field, the floating toolbar and the pill
# show, a note page's first line starts about 229 px down in a pane of
# about 1227 x 755 (the 52 px rail and 44 px title bar of the design, and the
# page's 51 px bar of controls above the text), and Notes, Scratch, and Focus open and fold the bar.
# It also checks that the note page zooms by Ctrl+=, its dialog, and Ctrl+-,
# Split three times keeps its zoom and scroll, and with one tab the right
# pane lists recent notes, where New note page opens one.
# Then Split goes on and off 21 times over a 20-page note page and a PDF:
# nothing piles up, the note's name and the PDF's pages are placed for
# the pane's new width in the first frame after each press, and each
# shown tab's name says its pane. Last, the pointer crosses the caption
# buttons, each of which lights in turn.
# The same window as an older Windows shows it has the line along its top
# edge and Windows 10's icon font for those buttons; without that it has
# neither.
# A run on Home: the last tab closed by its x, Ctrl+W and each menu leaves an
# empty strip, a note opened from anywhere is then the only tab, and Home is
# still there after a restart.
#   pwsh -File scripts/check-tabs.ps1
# It sends no input through Windows and never takes the foreground. Every
# launch passes --no-activate and --no-companion and drives the window with
# --replay, and reads the tabs from --report-focus.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-tabs')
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
# Each tabs line as the report printed it, and the tab switch timings.
function Read-Report([string[]]$lines) {
    $tabs = [Collections.Generic.List[object]]::new()
    $switches = @()
    $draws = @()
    foreach ($line in $lines) {
        if ($line -match "^tabs snapshot=\d+ view=(\S+) tabs=\[(.*)\] active=(\d+) side=(-|$q) keys=(\w+) bar=(\w+) unix-ms=\d+$") {
            $names = @([regex]::Matches($Matches[2], $q) | ForEach-Object { $_.Groups[1].Value })
            $tabs.Add([pscustomobject]@{
                    View = $Matches[1]; Tabs = $names; Active = [int]$Matches[3]
                    Side = if ($Matches[4] -eq '-') { $null } else { $Matches[5] }; Keys = $Matches[6]; Bar = $Matches[7]
                })
        } elseif ($line -like 'tabs *') {
            throw "a report line the check can't read: $line"
        } elseif ($line -match '^tab-switch-ms values=(.*)$') {
            $switches = @($Matches[1] -split ',' | ForEach-Object { [double]$_ })
        } elseif ($line -match '^tab-switch-draw-ms values=(.*)$') {
            $draws = @($Matches[1] -split ',' | ForEach-Object { $a, $b = $_ -split '/'; [pscustomobject]@{ Render = [double]$a; Painted = [double]$b } })
        }
    }
    [pscustomobject]@{ Tabs = $tabs.ToArray(); Switches = $switches; Draws = $draws; Steps = @($lines | Where-Object { $_ -like 'replay step=*' }); Lines = $lines }
}
function Show($t) { "$($t.View) [$($t.Tabs -join ', ')] active=$($t.Active) side=$(if ($t.Side) { $t.Side } else { '-' }) keys=$($t.Keys)" }

function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 150, [int]$quitAfter = 500) {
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

function Invoke-Flumen([string]$dir, [string]$replay, [string[]]$Extra = @(), [switch]$Fresh) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    # The notes bar starts folded. These replays click its rows, so
    # each launch starts as someone who left it open, keeping the saved tabs.
    $barFile = Join-Path $dir 'tabs.json'
    if (-not $Fresh) { New-Item -ItemType Directory -Force $dir | Out-Null
        $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
        $saved['notes_bar'] = $true
        [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-focus') + $Extra) { $psi.ArgumentList.Add($a) }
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
function Hover([string]$probe, [int]$nth = 0) { @{ hover = $probe; nth = $nth } }
function Text([string]$text) { @{ text = $text } }
function RightClick([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth; button = 'right' } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Key([string]$key) { @{ key = $key } }
function Pause([int]$ms) { @{ pause = $ms } }
function Ran($run, [object[]]$steps) { $run.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1 }
# The last tabs line at or before the step lines seen so far is not known,
# so each step's state is the last snapshot matching what it should show.
function Has($run, [scriptblock]$test) { @($run.Tabs | Where-Object $test).Count -gt 0 }

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$dir = Join-Path $Data 'tabs'
& "$examples\seed.exe" $dir 5 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed failed' }

# The list shows the newest first: Seeded Space 5 to 1. Space 3 is a note
# space, and the others are note pages.
# 0. In the window's first size five tabs are wider than the strip, which
# scrolls to the tab that was just opened.
$narrowDir = Join-Path $Data 'narrow'
& "$examples\seed.exe" $narrowDir 5 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed failed' }
$narrow = try {
    $null = Invoke-Flumen $narrowDir (Save-Replay 'narrow' @(
            foreach ($ix in 0..4) { Wait 'tree-note' $ix; Click 'tree-note' $ix; Wait 'note-name'; Pause 150 }
            Wait 'tab' 4))
    'it shows'
} catch { $_.Exception.Message -replace '(?s)^.*?\.json: ' }
Check ($narrow -ceq 'it shows') "the strip scrolls to a tab as it opens past its end ($narrow)"
$again = try {
    $null = Invoke-Flumen $narrowDir (Save-Replay 'narrow-again' @(Wait 'note-name'; Wait 'tab' 4))
    'it shows'
} catch { $_.Exception.Message -replace '(?s)^.*?\.json: ' }
Check ($again -ceq 'it shows') "and a restart that opens on that tab shows it in the strip ($again)"

$names = 5..1 | ForEach-Object { "Seeded Space $_" }
$Space = @{}; foreach ($k in 1..5) { $Space[$k] = "Seeded Space $k" }
function Drag([string]$probe, [int]$nth, [string]$to, [int]$toNth = 0, [double]$dx = 0) { @{ drag = $probe; nth = $nth; to = $to; to_nth = $toNth; dx = $dx } }
$steps = @(
    # 1. Five notes from the notes bar, each into its own tab.
    foreach ($ix in 0..4) { Wait 'tree-note' $ix; Click 'tree-note' $ix; Wait 'note-name'; Pause 150 }
    Wait 'tree-note'; Click 'tab' 4; Wait 'note-name'; Pause 200
    # 2. The active tab, the fifth, one place left.
    Key 'ctrl-shift-pageup'; Pause 200
    # 3. The first tab closed by its x, the active one by Ctrl+W, and both back,
    # then the new tab page by Ctrl+T, closed again by Ctrl+W.
    Hover 'tab' 0; Wait 'tab-close' 0; Click 'tab-close' 0; Pause 200; Key 'ctrl-w'; Pause 200
    Key 'ctrl-shift-t'; Pause 200; Key 'ctrl-shift-t'; Pause 300
    Key 'ctrl-t'; Wait 'new-tab-open'; Pause 200; Key 'ctrl-w'; Wait 'note-name'; Pause 300
    # 4. Split three times: on, off, on.
    Key 'ctrl-\'; Wait 'pane' 1; Pause 300; Key 'ctrl-\'; Pause 300; Key 'ctrl-\'; Wait 'pane' 1; Pause 300
    # 5. A click in the right pane gives it the keys, and F6 gives them back.
    Click 'pane' 1; Wait 'pane-keyed' 1; Pause 300; Key 'f6'; Wait 'pane-keyed' 0; Pause 300
    # 6. A tab dragged onto the right pane shows there; the note it replaces
    # stays a tab.
    Drag 'tab' 1 'drop-right'; Wait 'pane-keyed' 1; Pause 300
    # 7. The left pane's tab dragged onto the right pane swaps the two.
    Drag 'tab' 4 'drop-right'; Pause 300
    # 8. The first tab dragged along the strip, past the third's middle.
    Drag 'tab' 0 'tab' 2 20; Pause 300
    # 9. Split off, then a tab dropped on the page's right part splits with it
    # on the right.
    Key 'ctrl-\'; Pause 300; Drag 'tab' 1 'drop-beside'; Wait 'pane' 1; Pause 300
    # 10. Split off, then a tab dropped on the rest of the page opens in place.
    Key 'ctrl-\'; Pause 300; Drag 'tab' 0 'drop-here'; Pause 300
    # 11. A tab's menu: Open beside, then Move to the other pane.
    RightClick 'tab' 3; Wait 'tab-menu-beside'; Click 'tab-menu-beside'; Wait 'pane' 1; Pause 300
    RightClick 'tab' 0; Wait 'tab-menu-other'; Click 'tab-menu-other'; Pause 300
    # 12. A notes-bar row dragged onto the left pane, and a row's Open beside.
    Drag 'tree-note' 0 'drop-left'; Wait 'pane-keyed' 0; Pause 300
    RightClick 'tree-note' 1; Wait 'row-menu-beside'; Click 'row-menu-beside'; Wait 'pane-keyed' 1; Pause 300
    # 13. The Tasks page, and back by a click on the tab you were in.
    Key 'ctrl-4'; Wait 'tasks-add'; Pause 200; Click 'tab' 2; Wait 'pane' 1; Pause 300
    # 14. The right note zoomed in, and the divider dragged to the right
    # pane's middle.
    Key 'ctrl-='; Pause 300; Drag 'pane-divider' 0 'pane' 1; Pause 600
)
$run = Invoke-Flumen $dir (Save-Replay 'tabs' $steps) @('--window-size', '1280x800', '--report-pages')
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines$(if ($run.Lines) { '; ' + (@($run.Lines | Where-Object { $_ -like 'replay step=*failed*' }) -join ' ') }))"
$t = $run.Tabs
function Pane-Names($s) { $active = $s.Tabs[$s.Active]; if ($s.Keys -eq 'right') { @($s.Side, $active) } else { @($active, $s.Side) } }
# The state a snapshot shows: the tabs, the left and right panes' notes,
# and the pane with the keys.
function State($s) { $l, $r = Pane-Names $s; "$($s.Tabs -join '|') L=$l R=$r K=$($s.Keys)" }
function Seen([string]$tabs, $left, $right, [string]$keys) { Has $run { (State $_) -ceq "$tabs L=$left R=$right K=$keys" } }
Check (Has $run { $_.View -eq 'note' -and ($_.Tabs -join '|') -ceq ($names -join '|') -and $_.Active -eq 4 }) "five notes opened from the notes bar each get a tab, in the order they opened"
$moved = @($names[0..2]) + $names[4] + $names[3]
Check (Has $run { ($_.Tabs -join '|') -ceq ($moved -join '|') -and $_.Active -eq 3 }) "Ctrl+Shift+Page Up moves the active tab one place left ($($moved -join ', '))"
$closed = @($names[1..2]) + $names[3]
Check (Has $run { ($_.Tabs -join '|') -ceq ($closed -join '|') }) "the first tab's x and Ctrl+W close two tabs ($($closed -join ', '))"
$five = "$($Space[4])|$($Space[3])|$($Space[2])|$($Space[1])|$($Space[5])"
Check (Has $run { ($_.Tabs -join '|') -ceq $five -and -not $_.Side -and $_.Tabs[$_.Active] -ceq $Space[5] }) "Ctrl+Shift+T twice brings both back ($five)"
Check (Has $run { $_.View -eq 'new' -and $_.Tabs[$_.Active] -ceq 'New tab' }) 'Ctrl+T shows the new tab page in a tab of its own'
# Split three times: the states from just before the first press on.
$states = [Collections.Generic.List[string]]::new()
foreach ($s in $t) { if ($s.View -eq 'note') { $st = State $s; if ($states.Count -eq 0 -or $states[-1] -cne $st) { $states.Add($st) } } }
$before = "$five L=$($Space[5]) R= K=left"
$on = "$five L=$($Space[5]) R=$($Space[1]) K=left"
$at = $states.IndexOf($before)
$pressed = if ($at -ge 0 -and $at + 3 -lt $states.Count) { @($states[($at + 1)..($at + 3)]) } else { @() }
Check ($pressed.Count -eq 3 -and $pressed[0] -ceq $on -and $pressed[1] -ceq $before -and $pressed[2] -ceq $on) "Split three times keeps the tab order and you in $($Space[5]) with the keys, opening the last other tab you used on the right ($(@($pressed) -join ' / '))"
Check (Seen $five $Space[5] $Space[1] 'right') 'a click in the right pane gives it the keys'
Check ((Seen $five $Space[5] $Space[3] 'right') -and $states.Contains($on)) "a tab dragged onto the right pane shows there, and the note it replaced stays a tab ($($Space[3]) on the right, $($Space[1]) still in the strip)"
Check (Seen $five $Space[3] $Space[5] 'right') 'the left pane''s tab dragged onto the right pane swaps the two'
$order = "$($Space[3])|$($Space[2])|$($Space[4])|$($Space[1])|$($Space[5])"
Check (Seen $order $Space[3] $Space[5] 'right') "a tab dragged along the strip lands where the accent line was, and the panes keep their notes ($order)"
Check (Seen $order $Space[5] $Space[2] 'right') 'split off, a tab dropped on the page''s right part splits with it on the right'
Check (Seen $order $Space[3] '' 'left') 'split off, a tab dropped on the rest of the page opens in place'
Check (Seen $order $Space[3] $Space[1] 'right') 'a tab''s Open beside opens it on the right'
Check (Seen $order $Space[1] $Space[3] 'right') 'a tab''s Move to the other pane swaps it across'
Check (Seen $order $Space[5] $Space[3] 'left') 'a notes-bar row dragged onto the left pane shows there'
Check (Seen $order $Space[5] $Space[4] 'right') 'a row''s Open beside opens it in the pane you don''t work in'
Check (Has $run { $_.View -eq 'tasks' -and $_.Side }) 'the Tasks page shows with the tabs and the split kept'
$last = $t[-1]
Check ($last.View -eq 'note' -and (State $last) -ceq "$order L=$($Space[5]) R=$($Space[4]) K=right") "a click on the tab you were in goes back to both panes ($(Show $last))"
$painted = @($run.Lines | Where-Object { $_ -like 'probes-painted *' } | Select-Object -Last 1)
$paintedNames = if ($painted) { ($painted[0] -replace '^probes-painted names=', '') -split ',' } else { @() }
$missing = @(@('tab-drop-line', 'drop-here', 'drop-beside', 'drop-left', 'drop-right', 'drop-lit', 'tab-shown', 'pane-keyed', 'pane-divider') | Where-Object { $paintedNames -notcontains $_ })
Check ($missing.Count -eq 0) "the drop line, the drop zones lit under the pointer, the filled tab of the other pane, the accent line, and the divider showed (missing: $($missing -join ', '))"
# Each pane's last note page layout before the quit: the wider left pane
# at the zoom the note opened at, the right one zoomed in. Zoom is the one
# shown and Own the note's, which a pane narrower than the sheet shows at
# fit width.
function Layouts($lines) { @($lines | Where-Object { $_ -match '^pages-layout first-line=-?\d+ pane=(\d+)x\d+ zoom=([\d.]+) own=([\d.]+) fit=(yes|no)$' } | ForEach-Object { $null = $_ -match 'pane=(\d+)x\d+ zoom=([\d.]+) own=([\d.]+) fit=(yes|no)$'; [pscustomobject]@{ Width = [int]$Matches[1]; Zoom = $Matches[2]; Own = $Matches[3]; Fit = $Matches[4] -eq 'yes' } }) }
# Whether a layout shows its note at its own zoom, or narrower than the
# sheet at it, at fit width: the sheet's 794 units and 16 px either side
# fill the pane, to within a 1/40 step.
function Fits($layout) {
    $own = [double]$layout.Own; $zoom = [double]$layout.Zoom
    if (-not $layout.Fit) { return $zoom -eq $own }
    $zoom -lt $own -and 794 * $zoom + 32 -le $layout.Width + 0.5 -and 794 * ($zoom + 0.025) + 32 -gt $layout.Width
}
$wide = @(Layouts $run.Lines | Select-Object -Last 2)
$tabsFile = Get-Content -Raw (Join-Path $dir 'tabs.json') | ConvertFrom-Json
Check ($tabsFile.share -gt 0.6 -and $tabsFile.share -lt 0.9) "dragging the divider sets the panes' widths, which the tabs file keeps (share $($tabsFile.share))"
Check (@($tabsFile.zooms.PSObject.Properties).Count -ge 4) "the tabs file keeps each open note's zoom ($(@($tabsFile.zooms.PSObject.Properties | ForEach-Object { $_.Value }) -join ', '))"

# 15. A restart finds the same tabs, both panes, the keys in the right pane,
# the divider where it was, and each note at its zoom.
$again = @(Wait 'tab' 0; Wait 'pane-keyed' 1; Pause 800)
$restart = Invoke-Flumen $dir (Save-Replay 'restart' $again) @('--report-pages')
Check (Ran $restart $again) "the restart's replay ran all its steps and quit ($($restart.Steps.Count) step lines)"
$first = $restart.Tabs[0]
Check ($first -and (State $first) -ceq (State $last) -and $first.View -eq 'note') "a restart brings back the same tabs and both panes, with the keys in the pane you were in ($(if ($first) { Show $first }) after $(Show $last))"
$back = @(Layouts $restart.Lines | Select-Object -Last 2)
# The restart opens with the notes bar, as every launch here does, so the
# panes are narrower; the narrower is still the right one.
# The zoom kept and brought back is the note's own, and a note page shows
# at it in any pane, reflowing to the pane's width.
$zoomsBefore = @($wide | Sort-Object Width | ForEach-Object Own)
$zoomsAfter = @($back | Sort-Object Width | ForEach-Object Own)
$shown = { param($all) @($all | Sort-Object Width | ForEach-Object { "$($_.Zoom)$(if ($_.Fit) { ' fit' }) in $($_.Width)" }) -join ', ' }
Check ($zoomsBefore.Count -eq 2 -and ($zoomsAfter -join " ") -ceq ($zoomsBefore -join " ")) "each pane's note comes back at its own zoom (before: $($zoomsBefore -join ' '); after: $($zoomsAfter -join ' '))"
Check ($back.Count -eq 2 -and @($wide + $back | Where-Object { -not (Fits $_) }).Count -eq 0) "each pane shows its note at its own zoom, or narrower than the sheet at fit width (before: $(& $shown $wide); after: $(& $shown $back))"

# 10. Room to work: a fresh 1280 x 800 window on a note page.
$room = Join-Path $Data 'room'
& "$examples\seed.exe" $room --document 3 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed failed' }
$roomSteps = @(
    Wait 'note-name'; Wait 'tab-name'; Wait 'bar-select'; Wait 'pane-undo'; Pause 600
    # F2 turns the name into the field; once named, the sheet shows it.
    Key 'f2'; Wait 'note-rename'; Text 'Lisbon plan'; Key 'enter'; Wait 'note-heading'; Pause 200
    # A click on the heading renames in place, and Esc leaves it.
    Click 'note-heading'; Wait 'note-rename'; Key 'escape'; Wait 'note-heading'; Pause 200
    # The `...` menu's Rename.
    Click 'note-more'; Wait 'note-menu-rename'; Click 'note-menu-rename'; Wait 'note-rename'
    Text 'Trip to Lisbon'; Key 'enter'; Wait 'note-heading'; Pause 200
    # The note page zooms by its keys and the Zoom dialog, scrolls, and then
    # Split three times leaves it at that zoom and scroll, only narrower.
    Key 'ctrl-='; Pause 200; Click 'zoom-percent'; Wait 'zoom-step' 4; Click 'zoom-step' 4; Pause 200; Key 'ctrl--'; Pause 200
    @{ wheel = 5 }; Pause 400
    Key 'ctrl-\'; Pause 300; Key 'ctrl-\'; Pause 300; Key 'ctrl-\'; Wait 'recent-notes'; Pause 300
    # With one tab, the right pane lists recent notes, and New note page
    # opens one there.
    Click 'recent-new'; Wait 'pane-keyed' 1; Pause 300; Key 'ctrl-\'; Pause 300
    # Notes opens the bar, Scratch folds it, and Focus folds it too.
    Key 'ctrl-2'; Wait 'notes-bar'; Pause 200; Click 'rail' 0; Pause 300
    Key 'ctrl-2'; Wait 'notes-bar'; Pause 200; Key 'ctrl-3'; Pause 300
)
$roomRun = Invoke-Flumen $room (Save-Replay 'room' $roomSteps) @('--window-size', '1280x800', '--report-pages') -Fresh
Check (Ran $roomRun $roomSteps) "the room replay ran all its steps and quit ($($roomRun.Steps.Count) step lines)"
$rt = $roomRun.Tabs
Check ($rt.Count -gt 0 -and $rt[0].Bar -eq 'closed') "the notes bar starts folded ($(if ($rt) { $rt[0].Bar }))"
Check ((Has $roomRun { $_.Tabs -ccontains 'Lisbon plan' }) -and (Has $roomRun { $_.Tabs -ccontains 'Trip to Lisbon' })) 'F2 and the menu rename the note, and the tab carries the name'
$painted = @($roomRun.Lines | Where-Object { $_ -like 'probes-painted *' } | Select-Object -Last 1)
$paintedNames = if ($painted) { ($painted[0] -replace '^probes-painted names=', '') -split ',' } else { @() }
$missing = @(@('note-heading', 'note-rename', 'note-more', 'bar-select', 'pane-undo', 'tab-name', 'tab-split') | Where-Object { $paintedNames -notcontains $_ })
Check ($missing.Count -eq 0) "the heading, the rename field, the menu, the floating toolbar, the pill, and the title bar's tab and split all showed (missing: $($missing -join ', '))"
# Once the note is named its heading takes room on the first sheet, and
# before Ctrl+2 opens the bar the pane is the whole content area.
$layout = @($roomRun.Lines | Where-Object { $_ -match '^pages-layout first-line=2[23]\d pane=1227x' } | Select-Object -First 1)
$unnamed = @($roomRun.Lines | Where-Object { $_ -like 'pages-layout *' } | Select-Object -First 1)
$withBar = @($roomRun.Lines | Where-Object { $_ -like 'pages-layout *' } | Where-Object { $_ -match 'pane=98[0-4]x' })
$ok = $false
if ($layout -and $layout[0] -match '^pages-layout first-line=(\d+) pane=(\d+)x(\d+) zoom=([\d.]+) ') {
    $ok = [math]::Abs([int]$Matches[1] - 229) -le 6 -and [math]::Abs([int]$Matches[2] - 1227) -le 4 -and [math]::Abs([int]$Matches[3] - 755) -le 4
}
Check $ok "a named note page's first line starts about 229 px down in a pane of about 1227 x 755 under its bar ($layout; first frame: $unnamed)"
Check ($withBar.Count -ge 1) "the notes bar, open, is 245 px wide and leaves the note 982 px ($($withBar | Select-Object -First 1))"
$opened = [array]::IndexOf(@($rt | ForEach-Object Bar), 'open')
$folds = if ($opened -ge 0) { @($rt[$opened..($rt.Count - 1)] | Where-Object Bar -eq 'closed').Count } else { 0 }
Check ($opened -gt 0 -and $folds -gt 0 -and $rt[-1].Bar -eq 'closed' -and $rt[-1].View -eq 'focus') "Ctrl+2 opens the bar, and Scratch and Focus fold it away ($(@($rt | ForEach-Object { "$($_.View):$($_.Bar)" }) -join ' '))"
# A note page's own zoom, and Split three times on it.
$roomLayouts = @($roomRun.Lines | Where-Object { $_ -match '^pages-layout first-line=-?\d+ pane=\d+x\d+ zoom=[\d.]+ ' })
$at125 = @($roomLayouts | Where-Object { $_ -match 'pane=1227x\d+ zoom=1\.250 ' })
$full = @($roomLayouts | Where-Object { $_ -match 'pane=1227x\d+ zoom=1\.100 ' } | Select-Object -Last 1)
$half = @($roomLayouts | Where-Object { $_ -match 'pane=61[34]x' } | Select-Object -First 1)
Check ($at125.Count -ge 1 -and $full.Count -eq 1) "a note page zooms by Ctrl+=, the Zoom dialog's 125%, and Ctrl+- ($($at125 | Select-Object -First 1); $full)"
$line = { param($l) if ($l -match 'first-line=(-?\d+) pane=(\d+)x\d+ zoom=([\d.]+) ') { [pscustomobject]@{ Y = [int]$Matches[1]; W = [int]$Matches[2]; Zoom = $Matches[3] } } }
$f, $h = (& $line $full[0]), (& $line $half[0])
$wides = @($roomLayouts | Where-Object { $_ -match 'pane=1227x\d+ zoom=1\.100 ' } | ForEach-Object { (& $line $_).Y } | Select-Object -Last 2)
Check ($f -and $h -and $h.Y -lt 0 -and $h.Y -le $wides[0] -and $h.Zoom -eq $f.Zoom) "split, the note keeps its zoom, only narrower: first line at $($wides[0]) and $($f.Zoom) in $($f.W) px, then at $($h.Y) and $($h.Zoom) in $($h.W) px"
Check ($wides.Count -eq 2 -and $wides[0] -eq $wides[1]) "Split on and off again leaves the note scrolled where it was: first line at $($wides -join ', then at ')"
$roomStates = [Collections.Generic.List[string]]::new()
foreach ($s in $rt) { if ($s.View -ne 'focus') { $st = "$($s.Tabs -join '|') A=$($s.Tabs[$s.Active]) S=$($s.Side) K=$($s.Keys)"; if ($roomStates.Count -eq 0 -or $roomStates[-1] -cne $st) { $roomStates.Add($st) } } }
$alone = "Trip to Lisbon A=Trip to Lisbon S= K=left"
$beside = "Trip to Lisbon A=Trip to Lisbon S=Recent notes K=left"
$from = $roomStates.LastIndexOf($alone, [math]::Max(0, $roomStates.IndexOf($beside)))
$three = if ($from -ge 0 -and $from + 3 -lt $roomStates.Count) { @($roomStates[($from + 1)..($from + 3)]) } else { @() }
Check ($three.Count -eq 3 -and $three[0] -ceq $beside -and $three[1] -ceq $alone -and $three[2] -ceq $beside) "with one tab, Split three times shows the recent notes on the right and leaves the tab and the keys where they were ($($three -join ' / '))"
Check (Has $roomRun { $_.Tabs.Count -eq 2 -and $_.Keys -eq 'right' -and $_.Side -ceq 'Trip to Lisbon' }) "New note page in the recent notes opens a note on the right with the keys"

# 11. One quick measured run: Ctrl+Tab between two open 20-page note pages.
$speed = Join-Path $Data 'speed'
foreach ($k in 1..2) {
    & "$examples\seed.exe" $speed --document 20 | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'seed failed' }
}
$switch = @(
    Wait 'tree-note' 0; Click 'tree-note' 0; Wait 'note-name'; Pause 1500
    Wait 'tree-note' 1; Click 'tree-note' 1; Wait 'note-name'; Pause 1500
    foreach ($k in 1..8) { Key 'ctrl-tab'; Pause 400 }
)
$measured = Invoke-Flumen $speed (Save-Replay 'speed' $switch) @('--report-latency')
Check (Ran $measured $switch) "the measured run ran all its steps and quit ($($measured.Steps.Count) step lines)"
# The last eight are the Ctrl+Tab switches, between two editors already open.
$warm = @($measured.Switches | Select-Object -Last 8)
Check ($warm.Count -eq 8) "each Ctrl+Tab between the two open note pages is timed ($($warm.Count) timings)"
if ($warm.Count) {
    $sorted = @($warm | Sort-Object)
    "INFO tab switch to the frame after the one that drew it, ms: $($warm -join ', '); median $($sorted[[int][math]::Floor($sorted.Count / 2)]); worst $($sorted[-1])"
}
# The frame that draws the other note: from the key to its render, and to
# the end of the note's paint, so the second less the first is that
# frame's own work.
$draws = @($measured.Draws | Select-Object -Last 8)
if ($draws.Count) {
    $work = @($draws | ForEach-Object { [math]::Round($_.Painted - $_.Render, 2) })
    $sortedWork = @($work | Sort-Object)
    "INFO the switching frame, key to render / key to painted, ms: $(@($draws | ForEach-Object { "$($_.Render)/$($_.Painted)" }) -join ', ')"
    "INFO the switching frame's own work, ms: $($work -join ', '); median $($sortedWork[[int][math]::Floor($sortedWork.Count / 2)]); worst $($sortedWork[-1])"
}

# 12. Split pressed 20 times over a named 20-page note page and a PDF,
# ten with the note in the left pane and ten with the PDF there, then the
# pointer over the window's three caption buttons and back to a tab.
$splits = Join-Path $Data 'splits'
& "$examples\seed.exe" $splits --document 20 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed failed' }
$paper = Join-Path $Data 'paper.pdf'
& "$examples\make_pdf.exe" $paper 12 'zebra=3' | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'make_pdf failed' }
$splitSteps = @(
    Wait 'note-name'; Pause 600
    Key 'f2'; Wait 'note-rename'; Text 'Long read'; Key 'enter'; Wait 'note-heading'; Pause 200
    @{ pdf = 'open'; path = $paper }; Wait 'pdf-ready'; Pause 400
    Click 'tab' 0; Wait 'note-heading'; Pause 300
    foreach ($k in 1..10) { Key 'ctrl-\'; Pause 250 }
    Click 'tab' 1; Wait 'pdf-ready'; Pause 300
    foreach ($k in 1..10) { Key 'ctrl-\'; Pause 250 }
    Key 'ctrl-\'; Wait 'pane' 1; Pause 300
    foreach ($b in 'caption-min', 'caption-max', 'caption-close') { Hover $b; Pause 300 }
    Hover 'tab' 0; Pause 300
)
$splitRun = Invoke-Flumen $splits (Save-Replay 'splits' $splitSteps) @('--window-size', '1400x900', '--report-pages') -Fresh
Check (Ran $splitRun $splitSteps) "the split replay ran all its steps and quit ($($splitRun.Steps.Count) step lines)"
function Line($run, [string]$pattern) { [string]($run.Lines | Where-Object { $_ -match $pattern } | Select-Object -Last 1) }
$live = Line $splitRun '^split-live presses=\d+ values='
$counts = if ($live -match 'presses=(\d+) values=(.*)$') { [pscustomobject]@{ Presses = [int]$Matches[1]; Values = @($Matches[2] -split ',') } }
# Since fit width a press that narrows or widens the PDF changes the zoom
# it shows, so it asks for renders at the new scale: the editors and PDF
# panes stay the same, and renders in flight never pile up past the few
# pages near one pane's view.
$alive = @($counts.Values | ForEach-Object { ($_ -split '/')[0..1] -join '/' })
$inFlight = @($counts.Values | ForEach-Object { [int]($_ -split '/')[2] })
Check ($counts -and $counts.Presses -eq 21 -and $counts.Values.Count -eq 21 -and @($alive | Select-Object -Unique).Count -eq 1 -and @($inFlight | Where-Object { $_ -gt 4 }).Count -eq 0) "21 presses of Split leave the same editors and PDF panes as the first did, and never more than 4 renders in flight (editors/PDFs/renders after each: $(if ($counts) { $counts.Values -join ' ' }))"
$head = Line $splitRun '^split-heading '
Check ($head -match 'frames=([1-9]\d*) stale=0 ') "a note page's name is on its sheet's head in every frame, the first after each press too ($head)"
$pdfLine = Line $splitRun '^split-pdf '
Check ($pdfLine -match 'frames=([1-9]\d*) stale=0 ') "a PDF's pages are placed for the pane's width in every frame, the first after each press too ($pdfLine)"
$frames = Line $splitRun '^split-frame-ms values='
if ($frames) {
    $ms = @(($frames -replace '^split-frame-ms values=', '') -split ',' | ForEach-Object { [double]$_ })
    $sortedMs = @($ms | Sort-Object)
    "INFO each press's first frame, render to paint, ms: $($ms -join ', '); median $($sortedMs[[int][math]::Floor($sortedMs.Count / 2)]); first five $(@($ms | Select-Object -First 5) -join ', '); last five $(@($ms | Select-Object -Last 5) -join ', ')"
}
# Each shown tab's accessible name says its pane while split, and no tab's
# does when it isn't.
$labels = @($splitRun.Lines | Where-Object { $_ -match '^tab-labels ' } | ForEach-Object { , @([regex]::Matches($_, $q) | ForEach-Object { $_.Groups[1].Value }) })
$says = { param($l) ($l -join '|') }
Check (@($labels | Where-Object { (& $says $_) -ceq 'Long read, left pane|paper.pdf, right pane' }).Count -ge 1) 'split with the note on the left, the note''s tab says left pane and the PDF''s right pane'
Check (@($labels | Where-Object { (& $says $_) -ceq 'Long read, right pane|paper.pdf, left pane' }).Count -ge 1) 'split with the PDF on the left, the PDF''s tab says left pane and the note''s right pane'
Check (@($labels | Where-Object { (& $says $_) -ceq 'Long read|paper.pdf' }).Count -ge 1 -and @($labels | Where-Object { (& $says $_) -match 'pane' -and (& $says $_) -notmatch ', (left|right) pane' }).Count -eq 0) 'with Split off, the tabs say no pane'
$painted = @($splitRun.Lines | Where-Object { $_ -like 'probes-painted *' } | Select-Object -Last 1)
Check ($painted -and $painted[0] -match '(^|[=,])tab-shown(,|$)' -and $painted[0] -notmatch '(^|[=,])pane-mark(,|$)') 'while split, the shown tabs keep their kind icon, as the design does, and say their pane only in their names'
# The caption buttons: each lights in the frame after the pointer reaches
# it, one at a time, and none once it is back on a tab.
$lit = @($splitRun.Lines | Where-Object { $_ -match '^caption-lit ' } | ForEach-Object { if ($_ -match 'buttons=(\S+) after-move-ms=(-?[\d.]+)') { [pscustomobject]@{ Lit = $Matches[1]; Ms = [double]$Matches[2] } } })
$order = @($lit | ForEach-Object Lit) -join ' '
Check ($order -match '(^| )min max close -$') "the pointer over minimize, maximize, and close lights each in turn and only it, and none once it leaves for a tab ($order)"
"INFO caption button lit after the pointer's move, ms: $(@($lit | Select-Object -Last 4 | ForEach-Object { "$($_.Lit) $($_.Ms)" }) -join ', ')"

# Before Windows 11 the window draws a line along its top edge and takes
# the caption buttons from the older icon font; on Windows 11 neither.
$lookSteps = @(Wait 'caption-close'; Pause 300)
$looks = foreach ($build in '22000', '19045') {
    $run = Invoke-Flumen (Join-Path $Data "look$build") (Save-Replay "look$build" $lookSteps) @('--windows-build', $build) -Fresh
    [pscustomobject]@{ Ran = (Ran $run $lookSteps); Look = (Line $run '^window-look '); Painted = (Line $run '^probes-painted ') }
}
if ([Environment]::OSVersion.Version.Build -ge 22000) {
    Check ($looks[0].Ran -and $looks[0].Look -ceq 'window-look build=22000 font="Segoe Fluent Icons" blur=true' -and $looks[0].Painted -notmatch '[=,]top-line(,|$)') "on Windows 11 the caption buttons keep its icon font, the companion its blur, and no line is drawn along the top ($($looks[0].Look))"
}
Check ($looks[1].Ran -and $looks[1].Look -ceq 'window-look build=19045 font="Segoe MDL2 Assets" blur=false' -and $looks[1].Painted -match '[=,]top-line(,|$)') "on Windows 10 they take its icon font, the companion has no blur, and a line is drawn along the top ($($looks[1].Look))"

# 16. A note page flows to its pane: split, each pane keeps the note's own
# zoom, 100% here, and reflows its text, with the same part at the top. A
# zoom by hand steps from it, and Ctrl+0 goes back to 100%. A PDF in a
# pane narrower than its pages at its zoom shows at fit width.
$fitDir = Join-Path $Data 'fit'
& "$examples\seed.exe" $fitDir --document 20 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed failed' }
$fitSteps = @(
    Wait 'note-name'; Pause 600
    Key 'ctrl-\'; Wait 'recent-notes'; Pause 400; Key 'ctrl-\'; Pause 400
    @{ wheel = 5 }; Pause 500
    Key 'ctrl-\'; Wait 'recent-notes'; Pause 400; Key 'ctrl-\'; Pause 400; Key 'ctrl-\'; Wait 'recent-notes'; Pause 400
    Key 'ctrl-='; Pause 300; Key 'ctrl-0'; Pause 300
    Key 'ctrl-\'; Pause 400
)
$fitRun = Invoke-Flumen $fitDir (Save-Replay 'fit' $fitSteps) @('--window-size', '1280x800', '--report-pages') -Fresh
Check (Ran $fitRun $fitSteps) "the split zoom replay ran all its steps and quit ($($fitRun.Steps.Count) step lines)"
$fl = @($fitRun.Lines | ForEach-Object { if ($_ -match '^pages-layout first-line=(-?\d+) pane=(\d+)x\d+ zoom=([\d.]+) own=([\d.]+) fit=(yes|no)$') { [pscustomobject]@{ Y = [int]$Matches[1]; W = [int]$Matches[2]; Zoom = [double]$Matches[3]; Own = [double]$Matches[4]; Fit = $Matches[5] -eq 'yes'; Line = $_ } } })
function Next-At([int]$from, [scriptblock]$test) { for ($k = $from; $k -lt $fl.Count; $k++) { if (& $test $fl[$k]) { return $k } }; -1 }
Check ($fl.Count -ge 4 -and @($fl | Where-Object { $_.Fit -or $_.Zoom -ne $_.Own }).Count -eq 0) "a note page never shows at fit width, only at its own zoom ($(@($fl | Where-Object { $_.Fit -or $_.Zoom -ne $_.Own } | Select-Object -First 2 | ForEach-Object Line) -join '; '))"
$i1 = Next-At 0 { param($l) $l.W -lt 1227 -and $l.Zoom -eq 1 }
$i2 = if ($i1 -ge 0) { Next-At $i1 { param($l) $l.W -eq 1227 -and $l.Y -lt 0 } } else { -1 }
$i3 = if ($i2 -ge 0) { Next-At $i2 { param($l) $l.W -lt 1227 } } else { -1 }
$back = if ($i3 -ge 0) { Next-At $i3 { param($l) $l.W -eq 1227 } } else { -1 }
$i4 = if ($i3 -ge 0) { Next-At $i3 { param($l) $l.W -lt 1227 -and $l.Zoom -ne 1 } } else { -1 }
$i5 = if ($i4 -ge 0) { Next-At $i4 { param($l) $l.W -lt 1227 -and $l.Zoom -eq 1 } } else { -1 }
if ($i1 -gt 0 -and $i5 -gt 0) {
    $a = $fl[$i1 - 1]; $b = $fl[$i1]; $c = $fl[$i2]; $d = $fl[$i3]; $e = $fl[$i4]; $f = $fl[$i5]; $g = $fl[-1]
    Check ($a.W -eq 1227 -and $a.Zoom -eq 1 -and $b.Zoom -eq 1 -and $b.Y -eq $a.Y -and $g.W -eq 1227 -and $g.Zoom -eq 1) "split, a note page keeps 100% in the narrow pane and reflows, and a wide pane shows it at 100% again ($($a.Line); $($b.Line); last $($g.Line))"
    # The lines above the top one wrap more in the narrow pane, so the first
    # line moves up by what they grew, by less than they were scrolled, and
    # it is back where it was once the pane is wide again.
    $was = $fl[$i1].Y
    Check ($c.Y -lt 0 -and $d.Y -le $c.Y -and $c.Y - $d.Y -lt $was - $c.Y -and $back -gt 0 -and $fl[$back].Y -eq $c.Y) "split keeps the same part of the note at the pane's top: scrolled, the first line is at $($c.Y), at $($d.Y) in the narrow pane, and at $(if ($back -gt 0) { $fl[$back].Y }) again in the wide one"
    Check ($e.Zoom -eq 1.1 -and $e.Own -eq 1.1) "Ctrl+= in the narrow pane steps from 100% ($($e.Line))"
    Check ($f.Own -eq 1 -and $f.Zoom -eq 1) "Ctrl+0 goes back to 100% ($($f.Line))"
} else {
    Check $false "the split zoom replay showed a narrow pane at 100%, a scrolled wide pane, the narrow pane again, a zoom by hand, and Ctrl+0 ($($fl.Line -join '; '))"
}
$fitTabs = Get-Content -Raw (Join-Path $fitDir 'tabs.json') | ConvertFrom-Json
$kept = @($fitTabs.zooms.PSObject.Properties | ForEach-Object { $_.Value })
Check ($kept.Count -eq 1 -and $kept[0] -eq 1) "Ctrl+0 leaves the tabs file keeping 100% for the note ($($kept -join ', '))"

# A PDF split into a narrow pane fits there too, and comes back at its own
# zoom once Split is off, after a restart.
$fitPdf = Join-Path $Data 'fit.pdf'
& "$examples\make_pdf.exe" $fitPdf 4 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'make_pdf failed' }
$pdfDir = Join-Path $Data 'fit-pdf'
& "$examples\seed.exe" $pdfDir --document 1 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed failed' }
$pdfSteps = @(Wait 'note-name'; Pause 400; @{ pdf = 'open'; path = $fitPdf }; Wait 'pdf-ready'; Pause 500; Key 'ctrl-\'; Pause 800)
$pdfOn = Invoke-Flumen $pdfDir (Save-Replay 'fit-pdf' $pdfSteps) @('--window-size', '1280x800', '--report-pdf') -Fresh
$offSteps = @(Wait 'pdf-ready'; Pause 500; Key 'ctrl-\'; Pause 800)
$pdfOff = Invoke-Flumen $pdfDir (Save-Replay 'fit-pdf-off' $offSteps) @('--window-size', '1280x800', '--report-pdf') -Fresh
function Pdf-View($run) {
    $line = [string]($run.Lines | Where-Object { $_ -like 'pdf-view space="fit"*' } | Select-Object -Last 1)
    if ($line -match ' zoom=([\d.]+) fit=(\w+) own=([\d.]+) fitted=(\w+) ') { [pscustomobject]@{ Zoom = [double]$Matches[1]; Own = [double]$Matches[3]; Fitted = $Matches[4] -eq 'true'; Line = $line } }
}
$on, $off = (Pdf-View $pdfOn), (Pdf-View $pdfOff)
Check ($on -and $on.Fitted -and $on.Zoom -lt $on.Own) "split, a PDF narrower than its pages at its zoom shows at fit width ($(if ($on) { $on.Line.Substring(0, 90) }))"
Check ($on -and $off -and -not $off.Fitted -and $off.Zoom -eq $on.Own -and $off.Own -eq $on.Own) "with Split off after a restart, the PDF shows at its own zoom again ($(if ($off) { $off.Line.Substring(0, 90) }))"

# 17. Sideways: zoomed by hand past fit width in a split pane, a PDF shows
# a scrollbar along the bottom, and its thumb dragged to the end, or
# Shift+wheel, reaches the pages' right edge. A note page reflows to its
# pane at any zoom, so it has no sideways scrollbar.
function Painted-Probes($run) { $p = @($run.Lines | Where-Object { $_ -like 'probes-painted *' } | Select-Object -Last 1); if ($p) { ($p[0] -replace '^probes-painted names=', '') -split ',' } else { @() } }

$sidePdf = Join-Path $Data 'side.pdf'
& "$examples\make_pdf.exe" $sidePdf 3 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'make_pdf failed' }
function Pdf-Across($run) {
    $line = [string]($run.Lines | Where-Object { $_ -like 'pdf-view space="side"*' } | Select-Object -Last 1)
    if ($line -match ' scroll-x=(\d+) most-x=(\d+) ') { [pscustomobject]@{ X = [int]$Matches[1]; Most = [int]$Matches[2] } }
}
$pdfWays = [ordered]@{
    'thumb' = @{ drag = 'hscroll-thumb'; nth = 0; to = 'hscroll-end'; to_nth = 0; dx = 40 }
    'shift-wheel' = @{ scroll = 'pdf-view'; nth = 0; notches = 60; shift = $true }
}
foreach ($way in $pdfWays.Keys) {
    $sideDir = Join-Path $Data "side-$way"
    & "$examples\seed.exe" $sideDir --document 1 | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'seed failed' }
    $sideSteps = @(
        Wait 'note-name'; Pause 400; @{ pdf = 'open'; path = $sidePdf }; Wait 'pdf-ready'; Pause 400
        Key 'ctrl-\'; Pause 600; Click 'pdf-view'; Pause 200
        Key 'ctrl-='; Pause 200; Key 'ctrl-='; Pause 200; Key 'ctrl-='; Pause 500
        Wait 'hscroll-thumb'; $pdfWays[$way]; Pause 500
    )
    $side = Invoke-Flumen $sideDir (Save-Replay "side-$way" $sideSteps) @('--window-size', '1280x800', '--report-pdf') -Fresh
    $at = Pdf-Across $side
    $probes = Painted-Probes $side
    Check ((Ran $side $sideSteps) -and ($probes -contains 'hscroll-thumb') -and $at -and $at.Most -gt 0 -and $at.X -eq $at.Most) "zoomed past the narrow pane, a PDF shows a scrollbar, and $way reaches the pages' right edge (scroll $(if ($at) { "$($at.X) of $($at.Most)" }))"
}

# 18. Home. Closing the last tab, by its x, Ctrl+W, the Tab actions menu or
# the tab's own menu, shows Home over an empty strip. Nothing the tab keys,
# Split or the menu's muted rows do changes it. A note opened from anywhere
# is then the only tab, with no New tab beside it, and one moved to the Trash
# or left untouched leaves Home behind it.
$homeDir = Join-Path $Data 'home'
& "$examples\seed.exe" $homeDir 3 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed failed' }
$homePdf = Join-Path $Data 'home.pdf'
& "$examples\make_pdf.exe" $homePdf 1 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'make_pdf failed' }
$homeFile = Join-Path $Data 'From a file.md'
[IO.File]::WriteAllText($homeFile, 'A line.', $utf8)
function Closed([object[]]$by) { $by; Wait 'home-content'; Pause 250 }
$homeSteps = @(
    # The last note by Ctrl+W, then every key and button that needs a tab.
    Wait 'note-name'; Pause 400; Closed (Key 'ctrl-w')
    foreach ($key in 'ctrl-w', 'ctrl-tab', 'ctrl-shift-tab', 'ctrl-pagedown', 'ctrl-pageup', 'ctrl-shift-pageup', 'ctrl-shift-pagedown', 'ctrl-\', 'f6') { Key $key }
    Click 'tab-split'; Pause 200
    Click 'tab-actions'; Wait 'tab-actions-reopen'; Click 'tab-actions-split'; Click 'tab-actions-close'; Wait 'tab-actions-reopen'; Pause 200
    # The menu's Reopen, then the last note closed by its x.
    Click 'tab-actions-reopen'; Wait 'note-name'; Pause 250; Closed (Click 'tab-close')
    # A row of the notes bar, then Close tab in the Tab actions menu.
    Click 'tree-note' 1; Wait 'note-name'; Pause 250; Click 'tab-actions'; Wait 'tab-actions-close'; Closed (Click 'tab-actions-close')
    # Ctrl+Shift+T, then the x of the menu's own row for the tab.
    Key 'ctrl-shift-t'; Wait 'note-name'; Pause 250; Click 'tab-actions'; Wait 'tab-actions-tab-close'; Closed (Click 'tab-actions-tab-close')
    # A row dropped on the page, then the tab's own menu.
    Drag 'tree-note' 0 'drop-here'; Wait 'note-name'; Pause 250; RightClick 'tab'; Wait 'tab-menu-close'; Closed (Click 'tab-menu-close')
    # A row dropped on the strip, and a row's Open beside.
    Drag 'tree-note' 1 'tab-new'; Wait 'note-name'; Pause 250; Closed (Key 'ctrl-w')
    RightClick 'tree-note' 2; Wait 'row-menu-beside'; Click 'row-menu-beside'; Wait 'note-name'; Pause 250; Closed (Key 'ctrl-w')
    # The search, a file dropped on the window, and a PDF.
    Key 'ctrl-k'; Wait 'search-field'; Text 'Space 2'; Pause 500; Key 'enter'; Wait 'note-name'; Pause 250; Closed (Key 'ctrl-w')
    @{ dropped = $homeFile }; Wait 'note-name'; Pause 400; Closed (Key 'ctrl-w')
    @{ pdf = 'open'; path = $homePdf }; Wait 'pdf-ready'; Pause 400; Closed (Key 'ctrl-w')
    # The + button's New tab closes to Home, and gives way to a note.
    Click 'tab-new'; Wait 'new-tab-content'; Pause 250; Closed (Key 'ctrl-w')
    Key 'ctrl-t'; Wait 'new-tab-content'; Pause 250; Click 'tree-note' 1; Wait 'note-name'; Pause 250
    # With the recent notes on the right, the only tab's close ends the split.
    Key 'ctrl-\'; Wait 'recent-notes'; Pause 250; Closed (Click 'tab-close')
    # Home's own New note page by the keys (a button acts as Enter lets go); the note, never touched, goes as
    # its tab closes.
    Key 'tab'; Key 'tab'; Key 'tab'; @{ hold = 'enter' }; @{ release = 'enter' }; Wait 'note-name'; Pause 400; Closed (Key 'ctrl-w')
    # The only note, moved to the Trash.
    Click 'tree-note' 1; Wait 'note-name'; Pause 250; Click 'note-more'; Wait 'note-menu-trash'; Closed (Click 'note-menu-trash')
    # The last tab closed from the Tasks page stays there, and Notes goes to
    # Home.
    Click 'tree-note' 0; Wait 'note-name'; Pause 250; Key 'ctrl-4'; Wait 'tasks-add'; Pause 200
    Hover 'tab'; Wait 'tab-close'; Click 'tab-close'; Pause 250; Key 'ctrl-tab'; Pause 250; Closed (Key 'ctrl-2')
    # A task's link to a note.
    Key 'ctrl-4'; Wait 'tasks-add'; Click 'tasks-add'; Text 'Pack'; Key 'enter'; Wait 'task-title'; RightClick 'task-title'; Wait 'task-menu-link'; Click 'task-menu-link'
    Wait 'picker-field'; Text 'space 1'; Key 'enter'; Key 'escape'; Pause 300; Click 'task-title'; Wait 'inspector-note'; Click 'inspector-note'; Wait 'note-name'; Pause 250; Closed (Key 'ctrl-w')
)
$homeRun = Invoke-Flumen $homeDir (Save-Replay 'home' $homeSteps) @('--window-size', '1280x800')
Check (Ran $homeRun $homeSteps) "the Home replay ran all its steps and quit ($($homeRun.Steps.Count) step lines)"
# What the window went through, each state once in a row.
function Trail($run) {
    $trail = [Collections.Generic.List[string]]::new()
    foreach ($s in $run.Tabs) { $st = "$($s.View) [$($s.Tabs -join ', ')]$(if ($s.Side) { " beside $($s.Side)" })"; if ($trail.Count -eq 0 -or $trail[-1] -cne $st) { $trail.Add($st) } }
    $trail.ToArray()
}
$want = @(
    'note [Seeded Space 3]', 'home []'
    'note [Seeded Space 3]', 'home []', 'note [Seeded Space 2]', 'home []'
    'note [Seeded Space 2]', 'home []', 'note [Seeded Space 3]', 'home []'
    'note [Seeded Space 2]', 'home []', 'note [Seeded Space 1]', 'home []'
    'note [Seeded Space 2]', 'home []', 'note [From a file]', 'home []', 'note [home.pdf]', 'home []'
    'new [New tab]', 'home []', 'new [New tab]', 'note [From a file]', 'note [From a file] beside Recent notes', 'home []'
    'note [Untitled]', 'home []', 'note [From a file]', 'home []'
    'note [home.pdf]', 'tasks [home.pdf]', 'tasks []', 'home []'
    'tasks []', 'note [Seeded Space 1]', 'home []'
)
$trail = @(Trail $homeRun)
$off = 0; while ($off -lt [math]::Max($trail.Count, $want.Count) -and $trail[$off] -ceq $want[$off]) { $off++ }
$odd = if ($off -lt [math]::Max($trail.Count, $want.Count)) { ", then '$($trail[$off])' and not '$($want[$off])'" }
Check ($off -eq $want.Count -and $off -eq $trail.Count) "the last tab closed every way shows Home, a note opened from anywhere is the only tab, and the keys for tabs change nothing there ($off of $($want.Count) states$odd)"
function Bar-Titles($run) {
    $from = [array]::FindLastIndex([string[]]$run.Lines, [Predicate[string]] { $args[0] -like 'spaces-list *' })
    @($run.Lines[($from + 1)..($run.Lines.Count - 1)] | ForEach-Object { if ($_ -match "^spaces-row ix=\d+ title=$q ") { $Matches[1] } })
}
Check (((Bar-Titles $homeRun) -join ', ') -ceq 'home.pdf, Seeded Space 3, Seeded Space 2, Seeded Space 1') "the new note left untouched went as its tab closed, and the one in the Trash left the list ($((Bar-Titles $homeRun) -join ', '))"
$homeTabs = Get-Content -Raw (Join-Path $homeDir 'tabs.json') | ConvertFrom-Json
Check ($homeTabs.tabs.Count -eq 0 -and $homeTabs.active -eq 0 -and $null -eq $homeTabs.right) "Home is saved as no tabs ($($homeTabs.tabs.Count) tabs, active $($homeTabs.active))"

# Home again after a restart, on the first run, and when no saved note is
# there any more. None of the three makes a note.
$homeStarts = [ordered]@{ 'a restart' = $homeDir; 'the first run' = (Join-Path $Data 'home-first'); 'a start whose saved notes are gone' = (Join-Path $Data 'home-gone') }
Copy-Item -Recurse $homeDir $homeStarts[2]
[IO.File]::WriteAllText((Join-Path $homeStarts[2] 'tabs.json'), "{`"tabs`":[`"$('f' * 32)`",`"$('e' * 32)`"],`"active`":1,`"left`":1,`"right`":0,`"keyed`":`"right`",`"used`":[1,0],`"share`":0.5,`"notes_bar`":true}", $utf8)
$homeRows = @(4, 0, 4)
$n = 0
foreach ($start in $homeStarts.Keys) {
    $startSteps = @(Wait 'home-content'; Pause 700)
    $startRun = Invoke-Flumen $homeStarts[$start] (Save-Replay "home-start-$n" $startSteps) @('--window-size', '1280x800') -Fresh
    $startTrail = @(Trail $startRun)
    $rows = @(& "$examples\dump.exe" $homeStarts[$start] 2>$null | Where-Object { $_ -like 'space "*' }).Count
    Check ((Ran $startRun $startSteps) -and ($startTrail -join ' / ') -ceq 'home []' -and $rows -eq $homeRows[$n]) "$start shows Home and makes no note ($($startTrail -join ' / '); $rows notes)"
    $n++
}

$db = & "$examples\check_db.exe" $dir
Check ($db -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the database is clean ($db)"

if ($script:failures -gt 0) { "check-tabs failed: $script:failures of $($script:passes + $script:failures) checks"; exit 1 }
"check-tabs passed: $script:passes checks"
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
