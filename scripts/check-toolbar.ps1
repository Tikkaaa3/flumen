# Proves the editor's toolbar in the running app by clicking every button.
# Each block button turns an empty line and a line with text into its kind,
# a lit one gives a paragraph back, and one press turns all three lines of
# a selection. Bold, italic, and inline code by button mark the text typed
# next. Draw swaps the bar to the drawing tools, every tool, width, and
# colour lights when clicked, a pen stroke takes the picked width and
# colour, and Done, Ctrl+D, and Esc bring the text row back. After every
# press the keys stay with the editor, so the next typed text lands in the
# document, even when nothing had the focus before the press. Undo takes a
# button's change back. On a canvas with no caret the block and mark
# buttons are inert and say so in their tooltip, and a caret in a box wakes
# them. Every button's tooltip shows the table's text. In a code block the
# mark buttons are inert and unlit, and a selection of empty lines lights
# none. At the smallest window every button can be reached, with the Linked
# panel open too. A press during an IME composition leaves it to finish.
#   pwsh -File scripts/check-toolbar.ps1 [-Shots <folder>]
# It sends no input through Windows and never takes the foreground. Every
# launch passes --no-activate and --no-companion and drives the window with
# --replay. The bar's state comes from --report-toolbar, which prints each
# bar a frame drew and each tooltip as its view drew it. With -Shots it
# also saves PrintWindow captures of the bar on Pages in the light and dark
# themes, of the draw row, and of the bar on a canvas.
param(
    [string]$Exe = 'target\release\focus.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'focus-check-toolbar'),
    [string]$Shots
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

# The spec's buttons, in order, with the tooltip each must show.
$textRow = [ordered]@{
    'bar-text' = 'Text'; 'bar-h1' = 'Heading 1 (type # )'; 'bar-h2' = 'Heading 2 (type ## )'; 'bar-h3' = 'Heading 3 (type ### )'
    'bar-bulleted' = 'Bulleted list (type - )'; 'bar-numbered' = 'Numbered list (type 1. )'; 'bar-checklist' = 'Checklist (type [ ] )'
    'bar-code' = 'Code (type ```)'; 'bar-card' = 'Flashcard (type ?? )'; 'bar-image' = 'Image (paste or drag one in)'
    'bar-bold' = 'Bold (Ctrl+B)'; 'bar-italic' = 'Italic (Ctrl+I)'; 'bar-inline-code' = 'Inline code (Ctrl+`)'
    'bar-draw' = 'Draw (Ctrl+D)'
}
$drawRow = [ordered]@{
    'bar-pen' = 'Pen'; 'bar-eraser' = 'Eraser'; 'bar-stroke-eraser' = 'Stroke eraser'; 'bar-lasso' = 'Lasso'
    'bar-thin' = 'Thin'; 'bar-medium' = 'Medium'; 'bar-thick' = 'Thick'
    'bar-ink' = 'Ink'; 'bar-red' = 'Red'; 'bar-blue' = 'Blue'; 'bar-green' = 'Green'
    'bar-done' = 'Done (Esc)'
}
$inertNote = 'Click in a text box first'
$codeNote = 'Code has no formatting'
$marks = @('bar-bold', 'bar-italic', 'bar-inline-code')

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
        if ($line -cmatch '^toolbar snapshot=\d+ bar=(text|draw)$') {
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

function Start-Focus([string]$dir, [string]$replay, [string[]]$Extra = @()) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay) + $Extra) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.UseShellExecute = $false
    [Diagnostics.Process]::Start($psi)
}

function Invoke-Focus([string]$dir, [string]$replay, [string[]]$Extra = @()) {
    $p = Start-Focus $dir $replay (@('--report-toolbar') + $Extra)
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

function Click([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth; clicks = 1 } }
function Hover([string]$probe) { @{ hover = $probe; nth = 0 } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Pause([int]$ms) { @{ pause = $ms } }
function Ran($run, $steps) { $run.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1 }
function Space-Lines($dump, [string]$title) {
    $in = $false
    foreach ($line in $dump) {
        if ($line -like 'space *') { $in = $line -like "space `"$title`"*"; continue }
        if ($in -and $line -match '^\s*(p|h[123]|bullet|number|check|done|code:\S+|card|box|stroke) ') { $line.Trim() }
    }
}
# Whether every bar drawn shows its row's buttons in the table's order with
# the table's tooltips.
function Test-Rows($run) {
    foreach ($bar in $run.Bars) {
        $want = if ($bar.Row -eq 'text') { $textRow } else { $drawRow }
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

$kinds = [ordered]@{ h1 = 'h1'; h2 = 'h2'; h3 = 'h3'; bulleted = 'bullet'; numbered = 'number'; checklist = 'check'; code = 'code:plain'; card = 'card' }
$pages = @(
    Key 'ctrl-2'; Wait 'new-pages'; Click 'new-pages'; Wait 'space-trash'
    Text 'Bar'; Pause 300; Key 'enter'; Pause 300
    foreach ($k in $kinds.Keys) { Text "$k text"; Key 'enter'; Key 'enter' }
    Text 'lit line'; Key 'enter'; Text 'one'; Key 'enter'; Text 'two'; Key 'enter'; Text 'three'; Key 'enter'; Text 'undo me'; Key 'enter'
    Pause 200
    foreach ($id in $textRow.Keys) { Hover $id; Pause 700 }
    Key 'ctrl-home'
    foreach ($k in $kinds.Keys) { Click "bar-$k"; Key 'down'; Click "bar-$k"; Text "$k new"; Key 'down' }
    Click 'bar-h1'; Click 'bar-h1'; Key 'end'; Text '!'
    Key 'down'; Key 'home'; Key 'shift-down'; Key 'shift-down'; Key 'shift-end'; Click 'bar-checklist'; Key 'end'; Text '3'
    Key 'down'; Click 'bar-h2'; Pause 200; Key 'ctrl-z'; Key 'end'; Text '.'
    Key 'down'; @{ blur = $true }; Click 'bar-bold'; Text 'bold words'
    Click 'bar-bold'; Click 'bar-italic'; Text ' it'; Click 'bar-italic'; Click 'bar-inline-code'; Text ' cd'
    Click 'bar-draw'; Pause 200
    foreach ($id in $drawRow.Keys) { Hover $id; Pause 700 }
    Click 'bar-eraser'; Click 'bar-stroke-eraser'; Click 'bar-lasso'; Click 'bar-pen'
    Click 'bar-thin'; Click 'bar-medium'; Click 'bar-thick'
    Click 'bar-ink'; Click 'bar-blue'; Click 'bar-green'; Click 'bar-red'
    @{ down = @{ page = 1; x = 600; y = 900 } }
    @{ move = @{ page = 1; x = 640; y = 930 } }
    @{ move = @{ page = 1; x = 680; y = 900 } }
    @{ up = @{ page = 1; x = 700; y = 940 } }
    Pause 200; Click 'bar-done'; Pause 200; Text '#'
    Key 'ctrl-d'; Pause 200; Key 'escape'; Pause 200; Key 'ctrl-d'; Pause 200; Key 'ctrl-d'; Pause 300
)
$run = Invoke-Focus $dir (Save-Replay 'pages' $pages)
Check (Ran $run $pages) "the Pages replay ran all its steps and quit ($($run.Steps.Count) step lines)"
Check (Test-Rows $run) "every bar drawn shows its row's buttons in order with the table's tooltips ($($run.Bars.Count) bars)"

$expected = @(
    foreach ($k in $kinds.Keys) { "$($kinds[$k]) [] `"$k text`""; "$($kinds[$k]) [] `"$k new`"" }
    'p [] "lit line!"'
    'check [] "one"'; 'check [] "two"'; 'check [] "three3"'
    'p [] "undo me."'
    'p [b0-10 i10-13 c13-17] "bold words it cd#"'
)
$lines = @(Space-Lines (Get-Dump $dir) 'Bar')
$blocks = @($lines | Where-Object { $_ -notlike 'stroke *' })
Check (($blocks -join "`n") -ceq ($expected -join "`n")) "every block button turns a line with text and an empty line into its kind, the keys stay with the editor after each press, a lit button gives a paragraph back, one press turns three selected lines, undo takes a press back, and marks by button style the text typed next ($($blocks.Count) blocks)"
if (($blocks -join "`n") -cne ($expected -join "`n")) { Compare-Object $expected $blocks -SyncWindow 0 | ForEach-Object { "  $($_.SideIndicator) $($_.InputObject)" } }
$strokes = @($lines | Where-Object { $_ -like 'stroke *' })
Check ($strokes.Count -eq 1 -and $strokes[0] -cmatch '^stroke \d+ (text|margin) \d+ \d+ bold red ') "a pen stroke after Draw takes the thick width and red picked on the bar ($($strokes -join ' | '))"

$text = @($run.Bars | Where-Object Row -eq 'text')
Check (@($text | Where-Object { $_.Items['bar-h1'].Lit }).Count -ge 1 -and @($text | Where-Object { $_.Items['bar-code'].Lit }).Count -ge 1 -and @($text | Where-Object { $_.Items['bar-card'].Lit }).Count -ge 1) 'the button of the caret line''s kind is lit'
Check (@($text | Where-Object { (Lit $_) -ceq 'bar-checklist' }).Count -ge 1) 'a selection of three checklist lines lights Checklist alone'
Check (@($text | Where-Object { (Lit $_) -ceq 'bar-text,bar-bold' }).Count -ge 1 -and @($text | Where-Object { (Lit $_) -ceq 'bar-text,bar-italic' }).Count -ge 1 -and @($text | Where-Object { (Lit $_) -ceq 'bar-text,bar-inline-code' }).Count -ge 1) 'a mark button lights while the text typed next takes its mark'
$inertOnPages = @($run.Bars | ForEach-Object {
        $bar = $_
        $allowed = if ($bar.Items['bar-code'].Lit) { $marks } else { @() }
        $bar.Items.Keys | Where-Object { $bar.Items[$_].Inert -and $_ -cnotin $allowed }
    })
Check ($inertOnPages.Count -eq 0) "no button on Pages is inert but a mark button in code ($($inertOnPages -join ','))"

$drawLit = @(Draw-Lit $run)
$wantLit = @('bar-pen,bar-medium,bar-ink', 'bar-eraser,bar-medium,bar-ink', 'bar-stroke-eraser,bar-medium,bar-ink', 'bar-lasso,bar-medium,bar-ink', 'bar-pen,bar-medium,bar-ink', 'bar-pen,bar-thin,bar-ink', 'bar-pen,bar-medium,bar-ink', 'bar-pen,bar-thick,bar-ink', 'bar-pen,bar-thick,bar-blue', 'bar-pen,bar-thick,bar-green', 'bar-pen,bar-thick,bar-red')
Check (($drawLit[0..($wantLit.Count - 1)] -join ' / ') -ceq ($wantLit -join ' / ')) "each draw button lights when clicked ($($drawLit -join ' / '))"
$rows = @($run.Bars | ForEach-Object { $_.Row })
$switches = @(for ($i = 0; $i -lt $rows.Count; $i++) { if ($i -eq 0 -or $rows[$i] -ne $rows[$i - 1]) { $rows[$i] } })
Check (($switches -join ',') -ceq 'text,draw,text,draw,text,draw,text') "Draw, Done, Ctrl+D, and Esc swap the row ($($switches -join ','))"
$wantTips = @(@($textRow.Values) + @($drawRow.Values) | ForEach-Object { "$_|-" })
Check (Test-InOrder $wantTips $run.Tips) "hovering each button in turn shows its tooltip with the table's text ($($run.Tips.Count) tooltips shown)"
Check (@($run.Tips | Where-Object { $_ -cnotin $wantTips }).Count -eq 0) "every tooltip shown on Pages is a table's text with no note ($(@($run.Tips | Where-Object { $_ -cnotin $wantTips }) -join ' / '))"
Copy-Item -Recurse $dir (Join-Path $Data 'bar')

$canvas = @(
    Key 'ctrl-2'; Key 'ctrl-2'; Wait 'new-canvas'; Click 'new-canvas'; Wait 'space-trash'
    Text 'Board'; Pause 300; Key 'enter'; Pause 300
    Hover 'bar-h1'; Pause 700; Hover 'bar-draw'; Pause 700
    Click 'bar-h1'; Click 'bar-bold'; Text 'x'; Pause 200
    @{ down = @{ x = 200; y = 160 }; clicks = 1 }; @{ up = @{ x = 200; y = 160 } }
    Text 'boxed'; Click 'bar-h1'; Text '!'; Pause 200; Key 'escape'; Pause 200
)
$board = Invoke-Focus $dir (Save-Replay 'canvas' $canvas)
Check (Ran $board $canvas) "the canvas replay ran all its steps and quit ($($board.Steps.Count) step lines)"
Check (Test-Rows $board) "every bar on the canvas shows the table's buttons and tooltips ($($board.Bars.Count) bars)"
# The app reopens on Bar, so the canvas's bars come after its first inert one.
$first = @($board.Bars | Where-Object { @($_.Items.Values | Where-Object Inert).Count -gt 0 })[0]
$inert = @($first.Items.Keys | Where-Object { $first.Items[$_].Inert })
Check (($inert -join ',') -ceq (@($textRow.Keys | Where-Object { $_ -cnotin @('bar-image', 'bar-draw') }) -join ',')) "a canvas with no caret leaves every block and mark button inert, and Image and Draw awake ($($inert -join ','))"
Check (Test-InOrder @("Heading 1 (type # )|$inertNote", 'Draw (Ctrl+D)|-') $board.Tips) "an inert button's tooltip says to click in a text box first, and Draw's does not ($(@($board.Tips) -join ' / '))"
$woke = @($board.Bars | Where-Object { $_.Items['bar-h1'].Lit -and -not $_.Items['bar-h1'].Inert })
Check ($woke.Count -ge 1) 'a caret in a box wakes the buttons and lights its kind'
$boxed = @(Space-Lines (Get-Dump $dir) 'Board')
Check ($boxed.Count -eq 2 -and $boxed[0] -like 'box *' -and $boxed[1] -ceq 'h1 [] "boxed!"') "an inert press does nothing, and a press in a box acts on the box's line ($($boxed -join ' | '))"

$code = @(
    Key 'ctrl-2'; Wait 'new-pages'; Click 'new-pages'; Wait 'space-trash'
    Text 'Marks'; Pause 300; Key 'enter'; Pause 300; Key 'enter'; Key 'enter'
    Key 'ctrl-home'; Key 'shift-down'; Key 'shift-down'; Pause 200
    Key 'ctrl-end'; Click 'bar-code'; Text 'let'; Hover 'bar-bold'; Pause 700
    Click 'bar-bold'; Text ' x'; Key 'ctrl-i'; Text 'y'; Key 'shift-home'; Hover 'bar-italic'; Pause 700
)
$codeDir = Join-Path $Data 'code'
$inCode = Invoke-Focus $codeDir (Save-Replay 'code' $code)
Check (Ran $inCode $code) "the code replay ran all its steps and quit ($($inCode.Steps.Count) step lines)"
$codeBars = @($inCode.Bars | Where-Object { $_.Row -eq 'text' -and $_.Items['bar-code'].Lit })
$awake = @($codeBars | Where-Object { $b = $_; @($marks | Where-Object { $b.Items[$_].Lit -or -not $b.Items[$_].Inert }).Count -gt 0 })
Check ($codeBars.Count -ge 1 -and $awake.Count -eq 0) "with the caret or the selection in code, Bold, Italic, and Inline code are inert and unlit, after a click on Bold and Ctrl+I too ($($codeBars.Count) bars in code, $($awake.Count) awake)"
$markLit = @($inCode.Bars | Where-Object { $b = $_; @($marks | Where-Object { $b.Items[$_].Lit }).Count -gt 0 })
Check ($markLit.Count -eq 0) "a selection of empty lines lights no mark button ($($markLit.Count) bars with a mark lit)"
Check (Test-InOrder @("Bold (Ctrl+B)|$codeNote", "Italic (Ctrl+I)|$codeNote") $inCode.Tips) "a mark button's tooltip in code says code has no formatting ($(@($inCode.Tips) -join ' / '))"
$codeLines = @(Space-Lines (Get-Dump $codeDir) 'Marks')
Check (($codeLines -join ' | ') -ceq 'p [] "" | p [] "" | code:plain [] "let xy"') "the code block takes the typed text with no marks ($($codeLines -join ' | '))"

$narrow = @(
    Key 'ctrl-2'; Wait 'new-pages'; Click 'new-pages'; Wait 'space-trash'
    Text 'Narrow'; Pause 300; Key 'enter'; Pause 300
    foreach ($id in $textRow.Keys) { Hover $id }
    Click 'bar-draw'; Pause 200
    foreach ($id in $drawRow.Keys) { Hover $id }
    Click 'bar-done'; Pause 200
    Text '[] milk'; Key 'ctrl-shift-t'; Wait 'space-linked'; Click 'space-linked'; Wait 'linked-task'; Pause 200
    foreach ($id in $textRow.Keys) { Hover $id }
    Click 'bar-draw'; Pause 200
    foreach ($id in $drawRow.Keys) { Hover $id }
    Click 'bar-done'; Pause 200
)
$narrowDir = Join-Path $Data 'narrow'
$small = Invoke-Focus $narrowDir (Save-Replay 'narrow' $narrow) @('--window-size', '640x420')
Check (Ran $small $narrow) "at the 640 by 420 minimum window every button of both rows can be pointed at, Draw and Done clicked, and again with the Linked panel open ($($small.Steps.Count) step lines)"
$smallRows = @($small.Bars | ForEach-Object { $_.Row })
$smallSwitches = @(for ($i = 0; $i -lt $smallRows.Count; $i++) { if ($i -eq 0 -or $smallRows[$i] -ne $smallRows[$i - 1]) { $smallRows[$i] } })
Check (($smallSwitches -join ',') -ceq 'text,draw,text,draw,text') "Draw and Done swap the row at the minimum window, with Linked closed and open ($($smallSwitches -join ','))"

$ime = @(
    Key 'ctrl-2'; Wait 'new-pages'; Click 'new-pages'; Wait 'space-trash'
    Text 'Ime'; Pause 300; Key 'enter'; Pause 300; Text 'ab'
    @{ compose = "$([char]0x304B)$([char]0x306A)"; selected = @(2, 2) }
    Click 'bar-h1'; Click 'bar-bold'
    @{ commit = "$([char]0x304B)$([char]0x306A)" }
    Pause 200; Click 'bar-h1'; Pause 200
)
$imeDir = Join-Path $Data 'ime'
$composed = Invoke-Focus $imeDir (Save-Replay 'ime' $ime)
Check (Ran $composed $ime) "the IME replay ran all its steps and quit ($($composed.Steps.Count) step lines)"
$imeLines = @(Space-Lines (Get-Dump $imeDir) 'Ime')
$wantIme = "h1 [] `"ab$([char]0x304B)$([char]0x306A)`""
Check (($imeLines -join ' | ') -ceq $wantIme) "a press during a composition leaves it to finish once, and a press after the commit acts ($($imeLines -join ' | '))"

$db = & "$examples\check_db.exe" $dir
Check ($db -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the database is clean ($db)"

if ($Shots) {
    . "$PSScriptRoot\win.ps1"
    New-Item -ItemType Directory -Force $Shots | Out-Null
    foreach ($shot in @(
            , @('pages-light', 'bar', @(Pause 300; Key 'down'), @('--theme', 'light'))
            , @('pages-dark', 'bar', @(Pause 300; Key 'ctrl-end'), @('--theme', 'dark'))
            , @('draw', 'bar', @(Pause 300; Click 'bar-draw'; Click 'bar-blue'), @('--theme', 'light'))
            , @('canvas', 'toolbar', @(Pause 300), @('--theme', 'light'))
        )) {
        $shotDir = Join-Path $Data "shot-$($shot[0])"
        Copy-Item -Recurse (Join-Path $Data $shot[1]) $shotDir
        $p = Start-Focus $shotDir (Save-Replay "shot-$($shot[0])" $shot[2] -quitAfter 9000) $shot[3]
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
