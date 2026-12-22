# Proves that what was edited is what comes back. On one long note (300 blocks
# and a list, table, callout, code, card, picture and ink), one note
# space (boxes, a frame, a connection, ink over a picture) and one PDF with
# marks, it types, draws, undoes and redoes, exports, and quits. It then
# starts the app again on the same folder and compares what is stored and
# what an export writes with what they were before the restart. The same runs
# once with Vim mode off and once with it on.
#   pwsh -File scripts/check-restart.ps1
# It sends no input through Windows and never takes the foreground. The launch
# passes --no-activate and --no-companion and drives the window with --replay.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-restart')
)

$ErrorActionPreference = 'Stop'
$utf8 = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = $utf8
Set-Location (Split-Path $PSScriptRoot -Parent)
. "$PSScriptRoot\notes-bar.ps1"

& "$PSScriptRoot\fetch-pdfium.ps1"
cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}
function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 60, [int]$quitAfter = 800) {
    $t = 0
    $timed = foreach ($s in $steps) {
        if ($s.Contains('pause')) { $t += $s.pause; continue }
        $s.at = $t; $t += $gap; $s
    }
    $timed = @($timed) + @{ at = $t - $gap + $quitAfter; quit = $true }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 8 -Compress), $utf8)
    Save-NoteRows $path $timed
    $path
}
function Invoke-Flumen([string]$dir, [string]$name, [object[]]$steps) {
    $replay = Save-Replay $name $steps
    # The notes bar starts folded. These replays click its rows, so each
    # launch starts as someone who left it open, keeping the saved tabs.
    $barFile = Join-Path $dir 'tabs.json'
    $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
    $saved['notes_bar'] = $true
    [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress))
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--window-size', '1280x900', '--replay', $replay, '--report-focus', '--report-pdf')) { $psi.ArgumentList.Add($a) }
    # What the app keeps outside its data folder goes to a folder of the check's.
    $homeDir = Join-Path $Data 'home'
    New-Item -ItemType Directory -Force "$homeDir\Roaming", "$homeDir\Local" | Out-Null
    $psi.Environment['USERPROFILE'] = $homeDir
    $psi.Environment['HOME'] = $homeDir
    $psi.Environment['APPDATA'] = "$homeDir\Roaming"
    $psi.Environment['LOCALAPPDATA'] = "$homeDir\Local"
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(120000)) { throw "flumen did not quit after $replay" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($p.ExitCode -ne 0 -or $stderr.Result.Trim()) { throw "flumen exited $($p.ExitCode) after ${replay}: $($stderr.Result)" }
    $lines = @($stdout.Result -split "`r?`n" | Where-Object { $_ })
    Assert-NoteRows $replay $lines
    $lines
}
function Get-Dump([string]$dir) {
    $dump = & "$examples\dump.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    @($dump)
}
# The lines of one note in a dump, its header first.
function Section([string[]]$dump, [string]$title) {
    $in = $false
    @(foreach ($line in $dump) {
            if ($line -like 'space "*') { $in = $line -like "space `"$title`"*" }
            if ($in) { $line }
        })
}
function Pause([int]$ms) { @{ pause = $ms } }
function Key([string]$key, [int]$times = 1) { for ($i = 0; $i -lt $times; $i++) { @{ key = $key } } }
function Text([string]$text) { @{ text = $text } }
function Click([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
# A press at a character of the open note, and a stroke from it.
function At([int]$block, [int]$offset, [double]$dx = 1, [double]$dy = 8) { @{ block = $block; offset = $offset; dx = $dx; dy = $dy } }
function Press([hashtable]$at) { @{ down = $at }; @{ up = $at } }
function Stroke([hashtable[]]$path) {
    @{ down = $path[0] }
    foreach ($at in $path[1..($path.Count - 1)]) { @{ move = $at } }
    @{ up = $path[-1] }
}
# A drag on the PDF's first page, in points from its corner.
function Drag([double[]]$from, [double[]]$to) { @{ pdf = 'drag'; page = 0; from = $from; to = $to } }
# Every file an export left, by its path under the export's folder, with its hash.
function Files([string]$folder) {
    @(Get-ChildItem $folder -Recurse -File | Sort-Object FullName | ForEach-Object {
            "$($_.FullName.Substring($folder.Length)) $((Get-FileHash -Algorithm SHA256 $_.FullName).Hash)"
        })
}
# The first line two lists disagree on, for a failure's words.
function First-Difference([string[]]$a, [string[]]$b) {
    for ($i = 0; $i -lt [Math]::Max($a.Count, $b.Count); $i++) {
        if ($a[$i] -cne $b[$i]) { return "line $($i): `"$($a[$i])`" was `"$($b[$i])`"" }
    }
    'the same'
}
# Exports one note from its row's menu.
function Export([string]$title, [int]$row, [string]$path) {
    Note-Row click $title $row @{ button = 'right' }
    Wait 'row-menu-export'; @{ export = $path }; Wait 'filter-notice'; Pause 200; Click 'notice-dismiss'; Pause 200
}

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$dir = Join-Path $Data 'data'
& "$examples\seed.exe" $dir --export | Out-Null
& "$examples\seed.exe" $dir --document 30 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'the seeds failed' }
$pdf = Join-Path $Data 'paper.pdf'
& "$examples\make_pdf.exe" $pdf 2 | Out-Null
& "$examples\seed.exe" $dir --image-files (Join-Path $Data 'pictures') | Out-Null
$picture = Join-Path $Data 'pictures\shot.png'
$long = '30 pages'
$space = 'Exported Canvas'

# The table a person pastes, and the blocks they type under the last line: a
# nested list, a callout, code, a card, a quote with a link and a divider. A
# prefix makes its block as its last character is typed, so it goes by
# characters.
$table = "| Day | Plan | Cost |`n|:---|:---:|---:|`n| Mon | Rest and *read* | 4.50 |`n| Tue | Walk ~~far~~ | 12.00 |"
function Prefix([string]$text) { foreach ($c in $text.ToCharArray()) { @{ text = [string]$c } } }
$typed = @(
    Prefix '- '; Text 'Pack the bags'; Key 'enter'; Key 'tab'; Text 'Passport'; Key 'enter'; Key 'tab'; Text 'The '; Key 'ctrl-b'; Text 'long'; Key 'ctrl-b'; Text ' cable'
    Key 'enter' 4
    Prefix '> [!tip] '; Text 'Remember'; Key 'enter'; Text 'Trains leave from the north side.'; Key 'enter' 2
    Prefix '```'; Text 'fn main() {}'; Key 'enter'; Text 'let again = 1;'; Key 'enter' 2
    Prefix '?? '; Text 'Capital of Portugal'; Key 'enter'; Text 'Lisbon'; Key 'enter' 2
    Prefix '> '; Text 'A quote'; Key 'enter' 2
    Text '---'; Key 'enter'
)

# The long note: words in its middle, a marked word, a block taken out and
# brought back, a paste and a picture at its end, then a pen stroke, a
# highlighter stroke and a shape on it, each with some undone and redone.
$note = @(
    Note-Row click $long 0; Pause 500
    Press (At 40 5); Text 'Typed in the middle. '; Key 'ctrl-b'; Text 'bold '; Key 'ctrl-b'; Key 'enter'
    Text 'One more line'; Key 'ctrl-z' 2; Key 'ctrl-y' 2
    Press (At 60 0); Key 'shift-down' 4; Key 'backspace'; Key 'ctrl-z'; Key 'ctrl-y'; Key 'ctrl-z'
    Press (At 12 3); Key 'tab'; Key 'ctrl-end'; Key 'enter'
    $typed
    @{ clipboard = $table }; Key 'ctrl-v'; Pause 300; Key 'ctrl-z'; Key 'ctrl-y'; Pause 200
    @{ paste = @{ image = $picture } }; Pause 200; Key 'enter'; Text 'After the picture'; Pause 200
    Click 'bar-draw'; Key 'p'; Stroke (At 45 2), (At 45 8 0 14), (At 45 14 0 4), (At 45 20 0 12)
    Key 'h'; Stroke (At 46 2), (At 46 20)
    Key 'r'; Stroke (At 48 1), (At 48 10 0 20), (At 48 24 0 30)
    Key 'p'; Stroke (At 50 2), (At 50 9 0 12); Key 'ctrl-z'; Key 'ctrl-y'; Key 'ctrl-z'
    Key 'escape'; Key 'escape'; Pause 300
)
# The note space: ink over the picture, a rectangle in a frame, an arrow from
# one box to the next, a box typed on empty canvas and one moved.
function View([double]$x, [double]$y) { @{ x = $x; y = $y } }
$canvas = @(
    Note-Row click $space 2; Pause 500
    Click 'bar-draw'; Key 'p'; Stroke (View 660 510), (View 700 550), (View 760 520), (View 800 580)
    Key 'r'; Stroke (View 180 640), (View 220 660), (View 280 700)
    Click 'bar-draw'; Click 'bar-frame'; Stroke (View 130 600), (View 220 660), (View 340 740)
    Click 'bar-draw'; Key 'a'; Stroke (View 470 160), (View 500 160), (View 580 150)
    Key 'escape'; Key 'escape'; Pause 200
    @{ down = (View 830 270); clicks = 2 }; @{ up = (View 830 270) }; Pause 200; Text 'A box typed here'; Key 'escape'; Key 'escape'
    Key 'ctrl-z'; Key 'ctrl-y'; Pause 300
)
$marks = @(
    @{ pdf = 'open'; path = $pdf }; Wait 'pdf-ready'; Pause 500
    Click 'bar-draw'; Pause 200
    Key 'p'; Drag @(330, 240) @(420, 262); Pause 150
    Key 'r'; Drag @(440, 228) @(540, 278); Pause 150
    Key 'a'; Drag @(450, 375) @(540, 415); Pause 150
    Key 'p'; Drag @(100, 400) @(200, 420); Pause 150; Key 'ctrl-z'; Pause 100
    Click 'bar-done'; Pause 300
    Drag @(74, 117) @(300, 117); Click 'pdf-highlight'; Pause 200
    Click 'bar-text-tool'; Drag @(80, 210) @(80, 210); Text 'A typed note'; Pause 200; Key 'escape'; Key 'escape'; Pause 300
)
# Vim's keys on the same note: a line down and back, a line opened, words
# changed, and lines picked and cut, with undo, redo and repeat.
$vim = @(
    Note-Row click $long 1; Pause 500
    Press (At 80 4); Key 'escape'; Key 'd'; Key 'd'; Key 'p'; Key 'u'; Key 'ctrl-r'
    Key 'o'; Text 'Opened by Vim'; Key 'escape'; Key 'j' 3; Key '0'; Key 'c'; Key 'w'; Text 'Changed'; Key 'escape'
    Key 'j'; Key '.'; Key 'shift-v'; Key 'j'; Key 'd'; Key 'u'; Key 'ctrl-r'; Key 'u'
    Key 'shift-g'; Key 'o'; Text 'The last line, by Vim'; Key 'escape'; Pause 300
    Note-Row click $space 3; Pause 500
    @{ down = (View 830 350); clicks = 2 }; @{ up = (View 830 350) }; Pause 200; Text 'jk typed with Vim on'; Key 'escape'; Key 'escape'; Pause 300
)

# Runs the edits, exports, restarts, and compares. Every row is one lower
# once the PDF is in the bar.
function Test-Restart([string]$name, [object[]]$edits) {
    $was = Join-Path $Data "$name-before"; $is = Join-Path $Data "$name-after"
    New-Item -ItemType Directory -Force $was, $is | Out-Null
    $out = { param($to)
        Export $long 1 (Join-Path $to 'long.md')
        Export $space 3 (Join-Path $to 'space.md')
        Note-Row click 'paper.pdf' 0; Wait 'pdf-ready'; Pause 700
    }
    $start = Get-Dump $dir
    $run = Invoke-Flumen $dir "$name-edit" ($edits + (& $out $was))
    $stored = Get-Dump $dir
    Check ((Compare-Object $start $stored).Count -gt 0) "$name`: the edits are stored"
    # Everything opened and exported again, and nothing edited.
    $again = Invoke-Flumen $dir "$name-again" (@(Note-Row click $long 1; Pause 500; Note-Row click $space 3; Pause 500) + (& $out $is))
    $now = Get-Dump $dir
    foreach ($title in $long, $space) {
        $before = Section $stored $title; $after = Section $now $title
        Check ($before.Count -gt 1 -and ($before -join "`n") -ceq ($after -join "`n")) "$name`: `"$title`" is stored the same after a restart ($($before.Count) lines; $(First-Difference $before $after))"
    }
    Check (($stored -join "`n") -ceq ($now -join "`n")) "$name`: nothing else stored changed either ($(First-Difference $stored $now))"
    $a = Files $was; $b = Files $is
    Check ($a.Count -ge 4 -and ($a -join "`n") -ceq ($b -join "`n")) "$name`: the exports are the same files byte for byte ($($a.Count) files; $(First-Difference $a $b))"
    # A dump leaves out a PDF's marks, so the page itself says what it holds.
    $a = View-Line $run; $b = View-Line $again
    Check ($a -and $a -ceq $b) "$name`: the PDF shows the same marks ($b)"
    foreach ($field in 'strokes=1', 'shapes=1', 'lines=1', 'notes=1', 'markups=1') { Check ($b -match " $field( |$)") "$name`: the PDF still has $field" }
}
function View-Line([string[]]$lines) { @($lines | Where-Object { $_ -like 'pdf-view *' })[-1] -replace ' unix-ms=\d+$' }
function Set-Vim([bool]$on) {
    $file = Join-Path $dir 'drawing.json'
    $saved = if (Test-Path $file) { Get-Content -Raw $file | ConvertFrom-Json -AsHashtable } else { @{} }
    $saved['vim'] = $on
    [IO.File]::WriteAllText($file, (ConvertTo-Json $saved -Depth 10 -Compress))
}

Set-Vim $false
Test-Restart 'plain' ($note + $canvas + $marks)
$dump = Get-Dump $dir
$page = Section $dump $long; $board = Section $dump $space
$blocks = @($page | Where-Object { $_ -notmatch '^(space|view|stroke|shape|line|connection) ' })
Check ($blocks.Count -ge 300) "the long note holds at least 300 blocks ($($blocks.Count))"
foreach ($kind in 'bullet d2 ', 'check ', 'done ', 'table:3h', 'callout:tip', 'code:plain', 'card ', 'quote ', 'divider ', 'image ', 'stroke ', 'shape ') {
    Check (@($page | Where-Object { $_.StartsWith($kind) }).Count -ge 1) "the long note holds a $($kind.Trim())"
}
Check (@($board | Where-Object { $_ -like 'shape *' }).Count -ge 2 -and @($board | Where-Object { $_ -like 'shape * frame *' }).Count -ge 1) 'the note space holds a rectangle and a frame'
Check (@($board | Where-Object { $_ -like 'connection *' -or $_ -like 'line *' }).Count -ge 1 -and @($board | Where-Object { $_ -like '* "A box typed here"' }).Count -eq 1) 'the note space holds the arrow and the typed box'

Set-Vim $true
Test-Restart 'vim' $vim
$page = Section (Get-Dump $dir) $long
Check (@($page | Where-Object { $_ -like '*"Opened by Vim"' }).Count -eq 1 -and @($page | Where-Object { $_ -like '*"The last line, by Vim"' }).Count -eq 1 -and @($page | Where-Object { $_ -like '*"Changed *' }).Count -ge 1) 'Vim opened a line, changed a word and wrote the last line'
Check (@(Section (Get-Dump $dir) $space | Where-Object { $_ -like '*"jk typed with Vim on"' }).Count -eq 1) 'with Vim on, a new box takes its first letters as text'

if ($script:failures -gt 0) { "check-restart failed: $($script:failures) of $($script:passes + $script:failures) checks"; exit 1 }
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
"check-restart passed: $($script:passes) checks"
