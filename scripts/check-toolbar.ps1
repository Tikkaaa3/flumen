# Proves the editor's toolbar in the running app by clicking every button.
# The bar sits at the top of the main pane. Its main row picks the tool:
# select, Text, Draw, and Image, with the hand first on a canvas, where it
# lights when picked. Text swaps the row for the block and mark buttons and
# Done. Each block button turns an empty line and a line with text into
# its kind (Callout through its menu's Note), a lit one gives a paragraph back, heading and list step through
# their kinds, and one press turns all three lines of a selection. Bold and
# italic by button mark the text typed next. Draw swaps the row to the
# drawing tools, every tool, width, and colour lights when clicked, a pen
# stroke takes the picked width and colour, and Done, Ctrl+D, and Esc
# bring the main row back. After every press the keys stay with the
# editor, so the next typed text lands in the document, even when nothing
# had the focus before the press. Undo takes a button's change back. On a
# canvas with no caret the block and mark buttons are inert and say so in
# their tooltip, and a caret in a box wakes them. Every button's tooltip
# shows the table's text. In a code block the mark buttons are inert and
# unlit, and a selection of empty lines lights none. At the smallest window
# every button and the pane's undo and redo can be reached, with the Linked
# panel open too. A press during an IME composition leaves it to finish.
#   pwsh -File scripts/check-toolbar.ps1 [-Shots <folder>]
# It sends no input through Windows and never takes the foreground. Every
# launch passes --no-activate and --no-companion and drives the window with
# --replay. The bar's state comes from --report-toolbar, which prints each
# bar a frame drew and each tooltip as its view drew it. With -Shots it
# also saves PrintWindow captures of the bar on Pages in the light and dark
# themes, of the draw row, and of the bar on a canvas.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-toolbar'),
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

# The spec's buttons, in order, with the tooltip each must show. The main
# row has the hand only on a canvas.
$mainRow = [ordered]@{
    'bar-select' = 'Select · Esc'; 'bar-text-tool' = 'Text'; 'bar-new-card' = 'Flashcard · type ?? and a space'
    'bar-draw' = 'Draw · Ctrl+D'; 'bar-image' = 'Image: paste or drag one in · Ctrl+V'
}
# A note space's main row adds the hand before and the note card after.
$canvasRow = [ordered]@{ 'bar-hand' = 'Hand · hold Space' }
foreach ($id in $mainRow.Keys) { $canvasRow[$id] = $mainRow[$id] }
$canvasRow['bar-note-card'] = 'Note card: show another note here · N'
$textRow = [ordered]@{
    'bar-text' = 'Paragraph'; 'bar-heading' = 'Heading · type #, ## or ### and a space'; 'bar-list' = 'List · type - and a space, or type 1. and a space'
    'bar-checklist' = 'Checklist · type [] or [ ] and a space'; 'bar-quote' = 'Quote · type > and a space'
    'bar-callout' = 'Callout: pick a look · type !! or > [!note] and a space'; 'bar-table' = 'Table · type |a|b| then Enter'
    'bar-bold' = 'Bold · Ctrl+B'; 'bar-italic' = 'Italic · Ctrl+I'; 'bar-highlight' = 'Highlight · Ctrl+Shift+H, or type ==text=='
    'bar-strike' = 'Strikethrough · Ctrl+Shift+X, or type ~~text~~'; 'bar-link' = 'Link · Ctrl+Shift+K'; 'bar-code' = 'Code · type ```'
    'bar-done' = 'Done · Esc'
}
$drawRow = [ordered]@{
    'bar-pen' = 'Pen · P'; 'bar-highlighter' = 'Highlighter · H'; 'bar-eraser' = 'Eraser · E'; 'bar-stroke-eraser' = 'Stroke eraser · X'; 'bar-lasso' = 'Lasso · S'
    'bar-rectangle' = 'Rectangle · R'; 'bar-diamond' = 'Diamond · D'; 'bar-ellipse' = 'Ellipse · O'; 'bar-line' = 'Line · L'; 'bar-arrow' = 'Arrow · A'
    'bar-done' = 'Done · Esc'
}
$inertNote = 'Click in a text box first'
$codeNote = 'Code has no formatting'
$marks = @('bar-bold', 'bar-italic', 'bar-highlight', 'bar-strike', 'bar-link')

function Get-Dump([string]$dir) {
    $dump = & "$examples\dump.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    @($dump)
}

# Each bar the app drew, as its row and its buttons by id, and each tooltip
# shown, as `text|note`, in order.
function Read-Report([string[]]$lines) {
    $bars = [Collections.Generic.List[object]]::new()
    $tips = [Collections.Generic.List[string]]::new()
    foreach ($line in $lines) {
        if ($line -cmatch '^toolbar snapshot=\d+ bar=(main|text|draw)$') {
            $bars.Add([pscustomobject]@{ Row = $Matches[1]; Items = [ordered]@{} })
        } elseif ($line -cmatch '^toolbar-item id=(\S+) lit=(true|false) inert=(true|false) tip="(.*)"$') {
            $bars[$bars.Count - 1].Items[$Matches[1]] = [pscustomobject]@{ Lit = $Matches[2] -eq 'true'; Inert = $Matches[3] -eq 'true'; Tip = $Matches[4] }
        } elseif ($line -cmatch '^toolbar-tip text="(.*)" note=(-|"(.*)")$') {
            $tips.Add("$($Matches[1])|$(if ($Matches[2] -eq '-') { '-' } else { $Matches[3] })")
        }
    }
    [pscustomobject]@{
        Bars  = $bars.ToArray()
        Tips  = $tips.ToArray()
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

function Invoke-Flumen([string]$dir, [string]$replay, [string[]]$Extra = @()) {
    $p = Start-Flumen $dir $replay (@('--report-toolbar') + $Extra)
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
function Hover([string]$probe) { @{ hover = $probe; nth = 0 } }
# The Ribbon's text row scrolls sideways when the pane is too narrow for it,
# as the design's does. In the narrow run its first button is pointed at,
# the row is scrolled to its end with Shift and the wheel, and its last
# button and the pinned Done are pointed at; in a wide pane every button.
function Text-Hovers([int]$rest = 0, [switch]$Narrow) {
    $ids = @($textRow.Keys)
    # The Dock's text row is the Ribbon's, and scrolls the same.
    if ($Narrow) {
        $ids = @('bar-text', 'scroll', 'bar-code', 'bar-done')
    }
    foreach ($id in $ids) {
        if ($id -eq 'scroll') { @{ scroll = 'bar-text'; nth = 0; notches = 40; shift = $true }; continue }
        Hover $id
        if ($rest) { Pause $rest }
    }
}
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Pause([int]$ms) { @{ pause = $ms } }
# A block button's press. Callout opens its menu of looks, where Note is picked.
function Press([string]$k) { Click "bar-$k"; if ($k -eq 'callout') { Wait 'callout-look-note'; Click 'callout-look-note' } }
function Ran($run, $steps) { $run.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1 }
function Space-Lines($dump, [string]$title) {
    $in = $false
    foreach ($line in $dump) {
        if ($line -like 'space *') { $in = $line -like "space `"$title`"*"; continue }
        if ($in -and $line -match '^\s*(p|h[123]|bullet|number|check|done|code:\S+|callout:\S+|card|box|stroke) ') { $line.Trim() }
    }
}
# Whether every bar drawn shows its row's buttons in the table's order with
# the table's tooltips. A main row with the hand is a canvas's.
function Test-Rows($run) {
    foreach ($bar in $run.Bars) {
        $want = switch ($bar.Row) {
            'main' { if ($bar.Items.Contains('bar-hand')) { $canvasRow } else { $mainRow } }
            'text' { $textRow }
            default { $drawRow }
        }
        if ((@($bar.Items.Keys) -join ',') -cne (@($want.Keys) -join ',')) { return $false }
        foreach ($id in $want.Keys) { if ($bar.Items[$id].Tip -cne $want[$id]) { return $false } }
    }
    $run.Bars.Count -gt 0
}
# Whether `$want` appears in `$seen` in order, other entries allowed
# between, as a tooltip shows wherever the pointer rests after a click.
function Test-InOrder([string[]]$want, [string[]]$seen) {
    $at = 0
    foreach ($s in $seen) { if ($at -lt $want.Count -and $s -ceq $want[$at]) { $at++ } }
    $at -eq $want.Count
}
function Lit($bar) { @($bar.Items.Keys | Where-Object { $bar.Items[$_].Lit }) -join ',' }
# The distinct lit sets of the draw row, in order.
function Draw-Lit($run) {
    $seen = [Collections.Generic.List[string]]::new()
    foreach ($bar in $run.Bars) {
        if ($bar.Row -ne 'draw') { continue }
        $lit = Lit $bar
        if ($seen.Count -eq 0 -or $seen[-1] -cne $lit) { $seen.Add($lit) }
    }
    $seen.ToArray()
}

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$dir = Join-Path $Data 'toolbar'

# What one press of each block button gives a line.
$kinds = [ordered]@{ heading = 'h1'; list = 'bullet'; checklist = 'check'; code = 'code:plain'; callout = 'callout:note' }
$pages = @(
    Click 'notes-new'; Wait 'new-pages'; Click 'new-pages'; Wait 'note-name'
    Key 'f2'; Text 'Bar'; Pause 300; Key 'enter'; Pause 300
    foreach ($k in $kinds.Keys) { Text "$k text"; Key 'enter'; Key 'enter' }
    Text 'lit line'; Key 'enter'; Text 'one'; Key 'enter'; Text 'two'; Key 'enter'; Text 'three'; Key 'enter'; Text 'undo me'; Key 'enter'
    Text 'cycle h'; Key 'enter'; Text 'cycle l'; Key 'enter'
    Pause 200
    foreach ($id in $mainRow.Keys) { Hover $id; Pause 700 }
    Click 'bar-text-tool'; Pause 200
    Text-Hovers 700
    Key 'ctrl-home'
    foreach ($k in $kinds.Keys) { Press $k; Key 'down'; Press $k; Text "$k new"; Key 'down' }
    Click 'bar-checklist'; Click 'bar-checklist'; Key 'end'; Text '!'
    Key 'down'; Key 'home'; Key 'shift-down'; Key 'shift-down'; Key 'shift-end'; Click 'bar-checklist'; Key 'end'; Text '3'
    Key 'down'; Click 'bar-heading'; Pause 200; Key 'ctrl-z'; Key 'end'; Text '.'
    Key 'down'; Click 'bar-heading'; Click 'bar-heading'; Click 'bar-heading'
    Key 'down'; Click 'bar-list'; Click 'bar-list'
    Key 'down'; @{ blur = $true }; Click 'bar-bold'; Text 'bold words'
    Click 'bar-bold'; Click 'bar-italic'; Text ' it'; Click 'bar-italic'; @{ action = 'editor::InlineCode' }; Text ' cd'
    Click 'bar-done'; Pause 200
    Click 'bar-draw'; Pause 200
    foreach ($id in $drawRow.Keys) { Hover $id; Pause 700 }
    Click 'bar-eraser'; Click 'bar-stroke-eraser'; Click 'bar-lasso'; Click 'bar-pen'
    Click 'chip-width'; Click 'bar-thin'; Click 'bar-medium'; Click 'bar-thick'
    Click 'chip-stroke'; Click 'bar-ink'; Click 'bar-blue'; Click 'bar-green'; Click 'bar-red'
    @{ down = @{ page = 1; x = 600; y = 900 } }
    @{ move = @{ page = 1; x = 640; y = 930 } }
    @{ move = @{ page = 1; x = 680; y = 900 } }
    @{ up = @{ page = 1; x = 700; y = 940 } }
    Pause 200; Click 'bar-done'; Pause 200; Text '#'
    Key 'ctrl-d'; Pause 200; Key 'escape'; Pause 200; Key 'ctrl-d'; Pause 200; Key 'ctrl-d'; Pause 300
    Click 'bar-text-tool'; Pause 200; Key 'escape'; Pause 300
)
# The Ribbon's whole text row shows from a pane about 800 px wide; the
# narrow run below scrolls it.
$wide = if ($Toolbar -eq 'ribbon') { @('--window-size', '1400x860') } else { @() }
$run = Invoke-Flumen $dir (Save-Replay 'pages' $pages) $wide
Check (Ran $run $pages) "the Pages replay ran all its steps and quit ($($run.Steps.Count) step lines)"
Check (Test-Rows $run) "every bar drawn shows its row's buttons in order with the table's tooltips ($($run.Bars.Count) bars)"

$expected = @(
    foreach ($k in $kinds.Keys) { "$($kinds[$k]) [] `"$k text`""; "$($kinds[$k]) [] `"$k new`"" }
    'p [] "lit line!"'
    'check [] "one"'; 'check [] "two"'; 'check [] "three3"'
    'p [] "undo me."'
    'h3 [] "cycle h"'
    'number [] "cycle l"'
    'p [b0-10 i10-13 c13-17] "bold words it cd#"'
)
$lines = @(Space-Lines (Get-Dump $dir) 'Bar')
$blocks = @($lines | Where-Object { $_ -notlike 'stroke *' })
Check (($blocks -join "`n") -ceq ($expected -join "`n")) "every block button turns a line with text and an empty line into its kind, the keys stay with the editor after each press, a lit button gives a paragraph back, heading and list step through their kinds, one press turns three selected lines, undo takes a press back, and marks by button style the text typed next ($($blocks.Count) blocks)"
if (($blocks -join "`n") -cne ($expected -join "`n")) { Compare-Object $expected $blocks -SyncWindow 0 | ForEach-Object { "  $($_.SideIndicator) $($_.InputObject)" } }
$strokes = @($lines | Where-Object { $_ -like 'stroke *' })
Check ($strokes.Count -eq 1 -and $strokes[0] -cmatch '^stroke \d+ (text|margin) \d+ \d+ bold #e05255 ') "a pen stroke after Draw takes the thick width and red picked on the bar ($($strokes -join ' | '))"

$text = @($run.Bars | Where-Object Row -eq 'text')
Check (@($text | Where-Object { $_.Items['bar-heading'].Lit }).Count -ge 1 -and @($text | Where-Object { $_.Items['bar-code'].Lit }).Count -ge 1 -and @($text | Where-Object { $_.Items['bar-callout'].Lit }).Count -ge 1 -and @($text | Where-Object { $_.Items['bar-list'].Lit }).Count -ge 1) 'the button of the caret line''s kind is lit'
Check (@($text | Where-Object { (Lit $_) -ceq 'bar-checklist' }).Count -ge 1) 'a selection of three checklist lines lights Checklist alone'
Check (@($text | Where-Object { (Lit $_) -ceq 'bar-text,bar-bold' }).Count -ge 1 -and @($text | Where-Object { (Lit $_) -ceq 'bar-text,bar-italic' }).Count -ge 1) 'a mark button lights while the text typed next takes its mark'
$inertOnPages = @($run.Bars | ForEach-Object {
        $bar = $_
        $allowed = if ($bar.Items['bar-code'] -and $bar.Items['bar-code'].Lit) { $marks } else { @() }
        $bar.Items.Keys | Where-Object { $bar.Items[$_].Inert -and $_ -cnotin $allowed }
    })
Check ($inertOnPages.Count -eq 0) "no button on Pages is inert but a mark button in code ($($inertOnPages -join ','))"
$main = @($run.Bars | Where-Object Row -eq 'main')
Check ($main.Count -ge 1 -and @($main | Where-Object { (Lit $_) -cne 'bar-select' }).Count -eq 0) 'on Pages the main row has no hand and lights Select'

$drawLit = @(Draw-Lit $run)
$wantLit = @('bar-pen', 'bar-eraser', 'bar-stroke-eraser', 'bar-lasso', 'bar-pen')
Check (($drawLit[0..($wantLit.Count - 1)] -join ' / ') -ceq ($wantLit -join ' / ')) "each draw button lights when clicked ($($drawLit -join ' / '))"
$rows = @($run.Bars | ForEach-Object { $_.Row })
$switches = @(for ($i = 0; $i -lt $rows.Count; $i++) { if ($i -eq 0 -or $rows[$i] -ne $rows[$i - 1]) { $rows[$i] } })
Check (($switches -join ',') -ceq 'main,text,main,draw,main,draw,main,draw,main,text,main') "Text, Draw, Done, Ctrl+D, and Esc swap the row ($($switches -join ','))"
$wantTips = @(@($mainRow.Values) + @($textRow.Values) + @($drawRow.Values) | ForEach-Object { "$_|-" })
Check (Test-InOrder $wantTips $run.Tips) "hovering each button in turn shows its tooltip with the table's text ($($run.Tips.Count) tooltips shown)"
Check (@($run.Tips | Where-Object { $_ -cnotin $wantTips }).Count -eq 0) "every tooltip shown on Pages is a table's text with no note ($(@($run.Tips | Where-Object { $_ -cnotin $wantTips }) -join ' / '))"
Copy-Item -Recurse $dir (Join-Path $Data 'bar')

$canvas = @(
    Click 'notes-new'; Wait 'new-canvas'; Click 'new-canvas'; Wait 'note-name'
    Key 'f2'; Text 'Board'; Pause 300; Key 'enter'; Pause 300
    Hover 'bar-hand'; Pause 700; Hover 'bar-draw'; Pause 700
    Click 'bar-text-tool'; Pause 200; Hover 'bar-heading'; Pause 700
    Click 'bar-heading'; Click 'bar-bold'; Pause 200
    @{ down = @{ x = 200; y = 160 }; clicks = 1 }; @{ up = @{ x = 200; y = 160 } }
    Text 'boxed'; Click 'bar-heading'; Text '!'; Pause 200; Key 'escape'; Pause 200
    Click 'bar-done'; Pause 200; Click 'bar-hand'; Pause 200; Click 'bar-select'; Pause 200
)
$board = Invoke-Flumen $dir (Save-Replay 'canvas' $canvas) $wide
Check (Ran $board $canvas) "the canvas replay ran all its steps and quit ($($board.Steps.Count) step lines)"
Check (Test-Rows $board -Canvas) "every bar on the canvas shows the table's buttons and tooltips ($($board.Bars.Count) bars)"
$preLit = @($board.Bars | Where-Object { $_.Row -eq 'text' -and $_.Items['bar-heading'] -and $_.Items['bar-heading'].Lit -and $_.Items['bar-bold'].Lit -and -not $_.Items['bar-heading'].Inert })
Check ($preLit.Count -ge 1) 'on a canvas, block and mark buttons are awake before typing and light when pre-selected'
$hands = @($board.Bars | Where-Object { $_.Row -eq 'main' -and $_.Items['bar-hand'] })
Check ($hands.Count -ge 1 -and @($hands | Where-Object { (Lit $_) -ceq 'bar-hand' }).Count -ge 1 -and (Lit $hands[-1]) -ceq 'bar-select') "on a canvas the main row has the hand, which lights when picked, and Select takes over again ($(@($hands | ForEach-Object { Lit $_ }) -join ' / '))"
$boxed = @(Space-Lines (Get-Dump $dir) 'Board')
Check ($boxed.Count -eq 2 -and $boxed[0] -like 'box *' -and $boxed[1] -ceq 'h2 [b0-6] "boxed!"') "pre-selected heading and bold land on the new canvas box, and a heading press cycles it ($($boxed -join ' | '))"

$code = @(
    Click 'notes-new'; Wait 'new-pages'; Click 'new-pages'; Wait 'note-name'
    Key 'f2'; Text 'Marks'; Pause 300; Key 'enter'; Pause 300; Key 'enter'; Key 'enter'
    Click 'bar-text-tool'; Pause 200
    Key 'ctrl-home'; Key 'shift-down'; Key 'shift-down'; Pause 200
    Key 'ctrl-end'; Click 'bar-code'; Text 'let'; Hover 'bar-bold'; Pause 700
    Click 'bar-bold'; Text ' x'; Key 'ctrl-i'; Text 'y'; Key 'shift-home'; Hover 'bar-italic'; Pause 700
)
$codeDir = Join-Path $Data 'code'
$inCode = Invoke-Flumen $codeDir (Save-Replay 'code' $code) $wide
Check (Ran $inCode $code) "the code replay ran all its steps and quit ($($inCode.Steps.Count) step lines)"
$codeBars = @($inCode.Bars | Where-Object { $_.Row -eq 'text' -and $_.Items['bar-code'].Lit })
$awake = @($codeBars | Where-Object { $b = $_; @($marks | Where-Object { $b.Items[$_].Lit -or -not $b.Items[$_].Inert }).Count -gt 0 })
Check ($codeBars.Count -ge 1 -and $awake.Count -eq 0) "with the caret or the selection in code, Bold and Italic are inert and unlit, after a click on Bold and Ctrl+I too ($($codeBars.Count) bars in code, $($awake.Count) awake)"
$markLit = @($inCode.Bars | Where-Object { $b = $_; $_.Row -eq 'text' -and @($marks | Where-Object { $b.Items[$_].Lit }).Count -gt 0 })
Check ($markLit.Count -eq 0) "a selection of empty lines lights no mark button ($($markLit.Count) bars with a mark lit)"
Check (Test-InOrder @("Bold · Ctrl+B|$codeNote", "Italic · Ctrl+I|$codeNote") $inCode.Tips) "a mark button's tooltip in code says code has no formatting ($(@($inCode.Tips) -join ' / '))"
$codeLines = @(Space-Lines (Get-Dump $codeDir) 'Marks')
Check (($codeLines -join ' | ') -ceq 'p [] "" | p [] "" | code:plain [] "let xy"') "the code block takes the typed text with no marks ($($codeLines -join ' | '))"

$allRows = @(
    foreach ($id in $mainRow.Keys) { Hover $id }
    Click 'bar-text-tool'; Pause 200
    Text-Hovers -Narrow
    Click 'bar-done'; Pause 200; Click 'bar-draw'; Pause 200
    foreach ($id in $drawRow.Keys) { Hover $id }
    Click 'bar-done'; Pause 200
)
$narrow = @(
    Click 'notes-new'; Wait 'new-pages'; Click 'new-pages'; Wait 'note-name'
    Key 'f2'; Text 'Narrow'; Pause 300; Key 'enter'; Pause 300
    $allRows | ForEach-Object { $_.Clone() }
    Text '[] milk'; Key 'ctrl-shift-enter'; Wait 'space-linked'; Click 'space-linked'; Wait 'linked-task'; Pause 200
    $allRows | ForEach-Object { $_.Clone() }
    Hover 'pane-undo'; Hover 'pane-redo'
)
$narrowDir = Join-Path $Data 'narrow'
$small = Invoke-Flumen $narrowDir (Save-Replay 'narrow' $narrow) @('--window-size', '640x420')
Check (Ran $small $narrow) "at the 640 by 420 minimum window every button of the three rows and the pane's column can be pointed at, Text, Draw, and Done clicked, and again with the Linked panel open ($($small.Steps.Count) step lines)"
$smallRows = @($small.Bars | ForEach-Object { $_.Row })
$smallSwitches = @(for ($i = 0; $i -lt $smallRows.Count; $i++) { if ($i -eq 0 -or $smallRows[$i] -ne $smallRows[$i - 1]) { $smallRows[$i] } })
Check (($smallSwitches -join ',') -ceq 'main,text,main,draw,main,text,main,draw,main') "Text, Draw, and Done swap the row at the minimum window, with Linked closed and open ($($smallSwitches -join ','))"

$ime = @(
    Click 'notes-new'; Wait 'new-pages'; Click 'new-pages'; Wait 'note-name'
    Key 'f2'; Text 'Ime'; Pause 300; Key 'enter'; Pause 300; Click 'bar-text-tool'; Pause 200; Text 'ab'
    @{ compose = "$([char]0x304B)$([char]0x306A)"; selected = @(2, 2) }
    Click 'bar-heading'; Click 'bar-bold'
    @{ commit = "$([char]0x304B)$([char]0x306A)" }
    Pause 200; Click 'bar-heading'; Pause 200
)
$imeDir = Join-Path $Data 'ime'
$composed = Invoke-Flumen $imeDir (Save-Replay 'ime' $ime) $wide
Check (Ran $composed $ime) "the IME replay ran all its steps and quit ($($composed.Steps.Count) step lines)"
$imeLines = @(Space-Lines (Get-Dump $imeDir) 'Ime')
$wantIme = "h1 [] `"ab$([char]0x304B)$([char]0x306A)`""
Check (($imeLines -join ' | ') -ceq $wantIme) "a press during a composition leaves it to finish once, and a press after the commit acts ($($imeLines -join ' | '))"

# A press on the floating bar or the pane's pill never reaches the page
# under it, on a note space, a note page, and a PDF: with nothing picked and
# before any typing, each tool is picked, and the next press on the page
# uses it. Each replayed press that reaches a pane's page prints
# `pane-pressed`, by the test the page's own press handler uses.
function Through([string[]]$lines) { @($lines | Where-Object { $_ -like 'pane-pressed *' }) }
function All-Lines($dump, [string]$title) {
    $in = $false
    foreach ($line in $dump) {
        if ($line -like 'space *') { $in = $line -like "space `"$title`"*"; continue }
        if ($in) { $line.Trim() }
    }
}
function Run-Lines([string]$dir, [string]$name, [object[]]$steps, [string[]]$Extra = @()) {
    $p = Start-Flumen $dir (Save-Replay $name $steps) (@('--report-toolbar') + $Extra)
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try { if (-not $p.WaitForExit(120000)) { throw "flumen did not quit after $name" } } finally { if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force } }
    if ($p.ExitCode -ne 0 -or $stderr.Result.Trim()) { throw "flumen exited $($p.ExitCode) after ${name}: $($stderr.Result)" }
    @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}
$over = Join-Path $Data 'over'
# The Ribbon has only the zoom's percent, which opens the Zoom dialog, where
# 100% is picked; the Dock's pill zooms in and out.
$zoomPresses = if ($Toolbar -eq 'ribbon') { @(Click 'zoom-percent'; Wait 'zoom-step' 3; Click 'zoom-step' 3; Pause 200) } else { @(Click 'pane-zoom-in'; Pause 200; Click 'pane-zoom-out'; Pause 200) }
$spaceSteps = @(
    Click 'notes-new'; Wait 'new-canvas'; Click 'new-canvas'; Wait 'note-name'
    Key 'f2'; Text 'Tools'; Pause 300; Key 'enter'; Pause 300; @{ blur = $true }; Pause 200
    Click 'bar-draw'; Pause 200; Click 'bar-rectangle'; Pause 200
    @{ down = @{ x = 200; y = 220 } }; @{ move = @{ x = 260; y = 260 } }; @{ up = @{ x = 330; y = 300 } }; Pause 300
    # A shape leaves the draw row unless the tool is kept, so it opens again.
    Click 'bar-draw'; Pause 200; Click 'bar-pen'; Pause 200
    @{ down = @{ x = 200; y = 360 } }; @{ move = @{ x = 260; y = 380 } }; @{ up = @{ x = 330; y = 370 } }; Pause 300
    Click 'bar-done'; Pause 200; $zoomPresses
)
$spaceRun = Run-Lines $over 'over-space' $spaceSteps
$spaceDump = @(All-Lines (Get-Dump $over) 'Tools')
Check ((Through $spaceRun).Count -eq 0) "on a note space no press on the floating bar or the pill reaches the canvas ($((Through $spaceRun) -join ', '))"
Check (@($spaceDump | Where-Object { $_ -like 'shape * rectangle *' -or $_ -like 'shape *rectangle*' }).Count -eq 1 -and @($spaceDump | Where-Object { $_ -like 'stroke *' }).Count -eq 1 -and @($spaceDump | Where-Object { $_ -like 'box *' }).Count -eq 0) "with nothing picked, the rectangle and the pen are picked from the bar and the next press uses each, and no text box starts ($($spaceDump -join ' | '))"

$pageSteps = @(
    Click 'notes-new'; Wait 'new-pages'; Click 'new-pages'; Wait 'note-name'
    Key 'f2'; Text 'Paged'; Pause 300; Key 'enter'; Pause 300; @{ blur = $true }; Pause 200
    Click 'bar-draw'; Pause 200; Click 'bar-ellipse'; Pause 200
    @{ down = @{ page = 1; x = 300; y = 300 } }; @{ move = @{ page = 1; x = 350; y = 330 } }; @{ up = @{ page = 1; x = 420; y = 360 } }; Pause 300
    Click 'bar-done'; Pause 200; @{ blur = $true }; Click 'bar-text-tool'; Pause 200; Click 'bar-heading'; Text 'Head'; Pause 200
    $zoomPresses
)
$pageRun = Run-Lines $over 'over-page' $pageSteps
$pageDump = @(All-Lines (Get-Dump $over) 'Paged')
Check ((Through $pageRun).Count -eq 0) "on a note page no press on the floating bar or the pill reaches the page ($((Through $pageRun) -join ', '))"
Check (@($pageDump | Where-Object { $_ -like 'shape *ellipse*' }).Count -eq 1 -and @($pageDump | Where-Object { $_ -ceq 'h1 [] "Head"' }).Count -eq 1) "with nothing picked, the ellipse and a heading are picked from the bar and used ($($pageDump -join ' | '))"

$overPdf = Join-Path $Data 'over.pdf'
& "$examples\make_pdf.exe" $overPdf 2 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'make_pdf failed' }
$pdfSteps = @(
    Wait 'note-name'; @{ pdf = 'open'; path = $overPdf }; Wait 'pdf-ready'; Pause 400
    Click 'bar-draw'; Pause 200; Click 'bar-rectangle'; Pause 200; $(if ($Toolbar -eq 'ribbon') { Click 'zoom-percent'; Wait 'zoom-step' 3; Click 'zoom-step' 3; Pause 300 } else { Click 'pdf-zoom-in'; Pause 200; Click 'pdf-zoom-out'; Pause 300 })
    @{ pdf = 'drag'; page = 0; from = @(320, 240); to = @(420, 300) }; Pause 400
)
$pdfRun = Run-Lines $over 'over-pdf' $pdfSteps @('--report-pdf')
$pdfView = [string]($pdfRun | Where-Object { $_ -like 'pdf-view space="over"*' } | Select-Object -Last 1)
Check ((Through $pdfRun).Count -eq 1) "on a PDF no press on the floating bar or the pill reaches the pages, and the drag after does ($((Through $pdfRun) -join ', '))"
Check ($pdfView -match ' shapes=1 ') "the rectangle picked from the bar draws on the PDF ($(if ($pdfView -match '(strokes=\d+ shapes=\d+)') { $Matches[1] }))"

$db = & "$examples\check_db.exe" $dir
Check ($db -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the database is clean ($db)"

if ($Shots) {
    . "$PSScriptRoot\win.ps1"
    New-Item -ItemType Directory -Force $Shots | Out-Null
    foreach ($shot in @(
            , @('pages-light', 'bar', @(Pause 300; Key 'down'), @('--theme', 'light'))
            , @('pages-dark', 'bar', @(Pause 300; Key 'ctrl-end'), @('--theme', 'dark'))
            , @('draw', 'bar', @(Pause 300; Click 'bar-draw'; Click 'chip-stroke'; Click 'bar-blue'), @('--theme', 'light'))
            , @('canvas', 'toolbar', @(Pause 300), @('--theme', 'light'))
        )) {
        $shotDir = Join-Path $Data "shot-$($shot[0])"
        Copy-Item -Recurse (Join-Path $Data $shot[1]) $shotDir
        $p = Start-Flumen $shotDir (Save-Replay "shot-$($shot[0])" $shot[2] -quitAfter 9000) $shot[3]
        try {
            $h = Wait-Window -ProcessId $p.Id
            Start-Sleep -Milliseconds 5000
            Save-WindowShot $h (Join-Path $Shots "toolbar-$($shot[0]).png")
        } finally {
            if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
        }
    }
    "screenshots: $Shots"
}

if ($script:failures -gt 0) { "check-toolbar failed: $script:failures of $($script:passes + $script:failures) checks"; exit 1 }
"check-toolbar passed: $script:passes checks"
