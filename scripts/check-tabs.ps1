# The smoke check of tabs and the side pane, in the running app, about ten
# steps on the main path: five notes opened from the list into tabs, a tab
# moved by Ctrl+Shift+Page Up, closed by its x and by Ctrl+W and both
# brought back by Ctrl+Shift+T, the active note opened to the side by
# Ctrl+\, swapped by the side pane's button, the Tasks page and back by a
# click on a tab, another note opened to the side from its row's menu, and
# the new tab page by Ctrl+T. A restart then finds the same tabs, the same
# active tab, and the same note to the side. Last, one quick measured run
# switches between two open 20-page note pages by Ctrl+Tab and prints how
# long each switch took to draw; build mode prints it and checks no time.
# M19a adds a run in a 1280 x 800 window on fresh data: the notes bar
# starts folded, F2, a click on the heading, and the `...` menu's Rename
# each turn the name into the field, the floating toolbar and the pill
# show, a note page's first line starts about 150 px down in a pane of
# about 1228 x 764, and Notes, Scratch, and Focus open and fold the bar.
#   pwsh -File scripts/check-tabs.ps1
# It sends no input through Windows and never takes the foreground. Every
# launch passes --no-activate and --no-companion and drives the window with
# --replay, and reads the tabs from --report-focus.
param(
    [string]$Exe = 'target\release\focus.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'focus-check-tabs')
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

cargo build --release -q -p focus -p focus-store --bins --examples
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

function Invoke-Focus([string]$dir, [string]$replay, [string[]]$Extra = @(), [switch]$Fresh) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    # The notes bar starts folded since M19a. These replays click its rows, so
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
        if (-not $p.WaitForExit(90000)) { throw "focus did not quit after $replay" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($p.ExitCode -ne 0 -or $stderr.Result.Trim()) { throw "focus exited $($p.ExitCode) after ${replay}: $($stderr.Result)" }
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

# The list shows the newest first: Seeded Space 5 to 1.
$names = 5..1 | ForEach-Object { "Seeded Space $_" }
$steps = @(
    # 1. Five notes from the notes bar, each into its own tab.
    foreach ($ix in 0..4) { Wait 'space-row' $ix; Click 'space-row' $ix; Wait 'note-name'; Pause 150 }
    Wait 'space-row'; Click 'tab' 4; Wait 'note-name'; Pause 200
    # 2. The active tab, the fifth, one place left.
    Key 'ctrl-shift-pageup'; Pause 200
    # 3. The first tab closed by its x, the active one by Ctrl+W, and both back.
    Hover 'tab' 0; Wait 'tab-close' 0; Click 'tab-close' 0; Pause 200; Key 'ctrl-w'; Pause 200
    Key 'ctrl-shift-t'; Pause 200; Key 'ctrl-shift-t'; Pause 300
    # 4. The active note to the side.
    Key 'ctrl-\'; Wait 'side-name'; Pause 300
    # 5. Swapped with the main pane's note.
    Click 'side-swap'; Pause 300
    # 6. The Tasks page hides the side pane, and a click on a tab brings it back.
    Key 'ctrl-4'; Wait 'tasks-add'; Pause 200; Click 'tab' 0; Wait 'side-name'; Pause 300
    # 7. Another note to the side from its row's menu. Tasks folded the
    # notes bar away, so Notes on the rail opens it again.
    Click 'rail' 1; Wait 'space-row' 0; RightClick 'space-row' 0; Wait 'row-menu-side'; Click 'row-menu-side'; Wait 'side-name'; Pause 300
    # 8. The new tab page, then back to a note.
    Key 'ctrl-t'; Wait 'new-tab-open'; Pause 200; Click 'tab' 0; Wait 'note-name'; Pause 400
)
$run = Invoke-Focus $dir (Save-Replay 'tabs' $steps)
Check (Ran $run $steps) "the replay ran all its steps and quit ($($run.Steps.Count) step lines)"
$t = $run.Tabs
Check (Has $run { $_.View -eq 'note' -and ($_.Tabs -join '|') -ceq ($names -join '|') -and $_.Active -eq 4 }) "five notes opened from the notes bar each get a tab, in the order they opened"
$moved = @($names[0..2]) + $names[4] + $names[3]
Check (Has $run { ($_.Tabs -join '|') -ceq ($moved -join '|') -and $_.Active -eq 3 }) "Ctrl+Shift+Page Up moves the active tab one place left ($($moved -join ', '))"
$closed = @($names[1..2]) + $names[3]
Check (Has $run { ($_.Tabs -join '|') -ceq ($closed -join '|') }) "the first tab's x and Ctrl+W close two tabs ($($closed -join ', '))"
$back = @($t | Where-Object { $_.Tabs.Count -eq 5 -and $_.Side -eq $null } | Select-Object -Last 1)
Check ($back.Count -eq 1 -and @($back[0].Tabs | Sort-Object -Unique).Count -eq 5) "Ctrl+Shift+T twice brings both back ($(if ($back) { Show $back[0] }))"
$sided = @($t | Where-Object { $_.Side } | Select-Object -First 1)
Check ($sided.Count -eq 1 -and $sided[0].Tabs.Count -eq 4 -and $sided[0].Tabs -notcontains $sided[0].Side -and $sided[0].View -eq 'note') "Ctrl+\ opens the active note to the side and takes it out of the strip ($(if ($sided) { Show $sided[0] }))"
$swapped = @($t | Where-Object { $_.Side -and $sided -and $_.Side -cne $sided[0].Side } | Select-Object -First 1)
Check ($swapped.Count -eq 1 -and $swapped[0].Tabs -contains $sided[0].Side) "the swap button trades the side note for the active tab's ($(if ($swapped) { Show $swapped[0] }))"
Check (Has $run { $_.View -eq 'tasks' -and $_.Side }) 'the Tasks page shows with the tabs and the side note still in place'
$afterTasks = @($t | Where-Object { $_.View -eq 'tasks' } | Select-Object -Last 1)
Check (Has $run { $_.View -eq 'note' -and $_.Active -eq 0 -and $_.Side }) 'a click on a tab goes back to its note, with the side pane'
$fromRow = @($t | Where-Object { $_.Side -ceq $names[0] } | Select-Object -First 1)
Check ($fromRow.Count -eq 1 -and $fromRow[0].Tabs -notcontains $names[0] -and $fromRow[0].Keys -eq 'side') "Open to the side in a row's menu puts that note to the side and gives it the keys ($(if ($fromRow) { Show $fromRow[0] }))"
Check (Has $run { $_.View -eq 'new' -and $_.Tabs[$_.Active] -ceq 'New tab' }) 'Ctrl+T shows the new tab page in a tab of its own'
$last = $t[-1]
Check ($last.View -eq 'note' -and $last.Active -eq 0 -and $last.Side -ceq $names[0]) "the run ends on a note with a note to the side ($(Show $last))"

# 9. A restart finds the same tabs, active tab, and note to the side.
$again = @(Wait 'tab' 0; Wait 'side-name'; Pause 600)
$restart = Invoke-Focus $dir (Save-Replay 'restart' $again)
Check (Ran $restart $again) "the restart's replay ran all its steps and quit ($($restart.Steps.Count) step lines)"
$first = $restart.Tabs[0]
Check ($first -and ($first.Tabs -join '|') -ceq ($last.Tabs -join '|') -and $first.Active -eq $last.Active -and $first.Side -ceq $last.Side -and $first.View -eq 'note') "a restart brings back the same tabs, the same active tab, and the same note to the side ($(if ($first) { Show $first }) after $(Show $last))"

# 10. M19a, room to work: a fresh 1280 x 800 window on a note page.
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
    # Notes opens the bar, Scratch folds it, and Focus folds it too.
    Key 'ctrl-2'; Wait 'notes-bar'; Pause 200; Click 'rail' 0; Pause 300
    Key 'ctrl-2'; Wait 'notes-bar'; Pause 200; Key 'ctrl-3'; Pause 300
)
$roomRun = Invoke-Focus $room (Save-Replay 'room' $roomSteps) @('--window-size', '1280x800', '--report-pages') -Fresh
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
$layout = @($roomRun.Lines | Where-Object { $_ -match '^pages-layout first-line=1[45]\d pane=1228x' } | Select-Object -First 1)
$unnamed = @($roomRun.Lines | Where-Object { $_ -like 'pages-layout *' } | Select-Object -First 1)
$withBar = @($roomRun.Lines | Where-Object { $_ -like 'pages-layout *' } | Where-Object { $_ -match 'pane=996x' })
$ok = $false
if ($layout -and $layout[0] -match '^pages-layout first-line=(\d+) pane=(\d+)x(\d+) zoom=([\d.]+)$') {
    $ok = [math]::Abs([int]$Matches[1] - 150) -le 6 -and [math]::Abs([int]$Matches[2] - 1228) -le 4 -and [math]::Abs([int]$Matches[3] - 764) -le 4
}
Check $ok "a named note page's first line starts about 150 px down in a pane of about 1228 x 764 ($layout; first frame: $unnamed)"
Check ($withBar.Count -ge 1) "the notes bar, open, is 232 px wide and leaves the note 996 px ($($withBar | Select-Object -First 1))"
$opened = [array]::IndexOf(@($rt | ForEach-Object Bar), 'open')
$folds = if ($opened -ge 0) { @($rt[$opened..($rt.Count - 1)] | Where-Object Bar -eq 'closed').Count } else { 0 }
Check ($opened -gt 0 -and $folds -gt 0 -and $rt[-1].Bar -eq 'closed' -and $rt[-1].View -eq 'focus') "Ctrl+2 opens the bar, and Scratch and Focus fold it away ($(@($rt | ForEach-Object { "$($_.View):$($_.Bar)" }) -join ' '))"

# 11. One quick measured run: Ctrl+Tab between two open 20-page note pages.
$speed = Join-Path $Data 'speed'
foreach ($k in 1..2) {
    & "$examples\seed.exe" $speed --document 20 | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'seed failed' }
}
$switch = @(
    Wait 'space-row' 0; Click 'space-row' 0; Wait 'note-name'; Pause 1500
    Wait 'space-row' 1; Click 'space-row' 1; Wait 'note-name'; Pause 1500
    foreach ($k in 1..8) { Key 'ctrl-tab'; Pause 400 }
)
$measured = Invoke-Focus $speed (Save-Replay 'speed' $switch) @('--report-latency')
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

$db = & "$examples\check_db.exe" $dir
Check ($db -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the database is clean ($db)"

if ($script:failures -gt 0) { "check-tabs failed: $script:failures of $($script:passes + $script:failures) checks"; exit 1 }
"check-tabs passed: $script:passes checks"
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
