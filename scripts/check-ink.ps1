# Proves the pen in the running app on the seeded 20-page document.
#   pwsh -File scripts/check-ink.ps1
# It sends no input through Windows and never takes the foreground, so it
# can run while someone else uses this PC. Every launch passes --no-activate
# and drives the editor with --replay, which feeds pointer, key, and text
# events to the editor's own handlers. Pointer events name a character
# (block index, byte offset, and an offset from its caret) or a point on a
# sheet, so the strokes land where the script means on any display.
#
# Every launch passes --report-ink and --report-pages. When the app quits
# it prints each settled snapshot of the strokes (anchor, sheet, origin,
# and bounds in page units on that sheet) and of the page placement. The
# checks read those, the dump, and check_db.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-ink'),
    # The toolbar style to run in, dock or ribbon (--toolbar); the setting by default.
    [ValidateSet('', 'dock', 'ribbon')][string]$Toolbar = ''
)
$styleArgs = if ($Toolbar) { @('--toolbar', $Toolbar) } else { @() }

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$invariant = [Globalization.CultureInfo]::InvariantCulture
$utf8 = [Text.UTF8Encoding]::new($false)

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}

function Get-Dump([string]$dir) {
    $dump = & "$examples\dump.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    return @($dump)
}

# The dump prints each block's text as a Rust string literal.
function Read-Text([string]$line) {
    if ($line -notmatch '^\S+ \[[^\]]*\] "(.*)"$') { throw "unreadable dump line: $line" }
    [regex]::Replace($Matches[1], '\\(u\{([0-9a-fA-F]+)\}|.)', {
            param($m)
            if ($m.Groups[2].Success) { return [char]::ConvertFromUtf32([Convert]::ToInt32($m.Groups[2].Value, 16)) }
            switch -CaseSensitive ($m.Groups[1].Value) { 'n' { "`n" } 't' { "`t" } 'r' { "`r" } '0' { [string][char]0 } default { $m.Groups[1].Value } }
        })
}

function Read-Blocks($dump) {
    @($dump | Where-Object { $_ -notlike 'space *' -and $_ -notlike 'stroke *' } | ForEach-Object { Read-Text $_ })
}

function Read-DumpStrokes($dump) {
    @($dump | Where-Object { $_ -like 'stroke *' } | ForEach-Object {
            $f = $_ -split ' '
            [pscustomobject]@{ Seq = [int]$f[1]; Anchor = $f[2]; Block = [int]$f[3]; At = [int]$f[4]; Line = $_ }
        })
}

# Six characters of `text` from byte offset `at`.
function Get-TextAt([string]$text, [int]$at) {
    $bytes = $utf8.GetBytes($text)
    $rest = $utf8.GetString($bytes, $at, $bytes.Length - $at)
    $rest.Substring(0, [Math]::Min(6, $rest.Length))
}

# The first word of at least $min ASCII letters whose bytes lie in
# $from..$to, as byte offsets [start, end).
function Find-Word([string]$text, [int]$from, [int]$to, [int]$min = 5, [switch]$Last) {
    $found = @()
    foreach ($m in [regex]::Matches($text, "(?<![^ ])[A-Za-z]{$min,}(?![^ ])")) {
        $s = $utf8.GetByteCount($text.Substring(0, $m.Index))
        $e = $s + $m.Length
        if ($s -ge $from -and $e -le $to) { $found += , @($s, $e, $m.Value) }
    }
    if ($found.Count -eq 0) { throw "no word of $min letters in bytes $from..$to of: $text" }
    if ($Last) { $found[-1] } else { $found[0] }
}

function Read-Number([string]$s) { [decimal]::Parse($s, $invariant) }

function Read-Stroke([string]$line) {
    $n = '(-?[\d.]+)'
    if ($line -notmatch "^ink-stroke seq=(\d+) anchor=(text|margin) block=(\d+) at=(\d+) sheet=(\d+) origin=$n,$n bounds=$n,$n,$n,$n$") {
        throw "unreadable ink line: $line"
    }
    $m = $Matches
    $x = Read-Number $m[6]; $y = Read-Number $m[7]
    $l = Read-Number $m[8]; $t = Read-Number $m[9]; $r = Read-Number $m[10]; $b = Read-Number $m[11]
    [pscustomobject]@{
        Line = $line; Seq = [int]$m[1]; Anchor = $m[2]; Block = [int]$m[3]; At = [int]$m[4]; Sheet = [int]$m[5]
        X = $x; Y = $y; Right = $r
        Rel = "$($l - $x),$($t - $y),$($r - $x),$($b - $y)"
        Numbers = @($x, $y, $l, $t, $r, $b)
    }
}

# Two strokes resolve to the same place: the same anchor and sheet, and
# origins and bounds within float noise of each other.
function Test-SamePlace($a, $b) {
    if ($a.Anchor -ne $b.Anchor -or $a.Block -ne $b.Block -or $a.At -ne $b.At -or $a.Sheet -ne $b.Sheet) { return $false }
    for ($i = 0; $i -lt 6; $i++) { if ([Math]::Abs($a.Numbers[$i] - $b.Numbers[$i]) -gt 0.011) { return $false } }
    $true
}

function Get-Counts($report) { (@($report.Ink | ForEach-Object { $_.Count }) -join ',') }

function Read-Placement([string]$line) {
    if ($line -notmatch '^pages count=(\d+) zoom=([\d.]+) caret-page=(\d+) view-page=(\d+) anchor=(\d+):(\d+) head=(\d+):(\d+) starts=(.*)$') {
        throw "unreadable report line: $line"
    }
    $m = $Matches
    $starts = @($m[9] -split ' ' | ForEach-Object { $f = $_ -split ':'; , @([int]$f[0], [int]$f[1]) })
    [pscustomobject]@{
        Line = $line; Anchor = "$($m[5]):$($m[6])"; Head = "$($m[7]):$($m[8])"; Breaks = $m[9]; Starts = $starts
    }
}

# A replay under construction: steps with the time each runs at.
function New-Replay { $script:steps = [Collections.Generic.List[object]]::new(); $script:t = 0 }
function Add-Step($step, [int]$then) { $step.at = $script:t; $script:steps.Add($step); $script:t += $then }
function At-Char([int]$block, [int]$offset, [double]$dx, [double]$dy) { [ordered]@{ block = $block; offset = $offset; dx = $dx; dy = $dy } }
function Send-Key([string]$key) { Add-Step @{ key = $key } 120 }
function Send-Action([string]$name) { Add-Step @{ action = "editor::$name" } 120 }
function Send-Text([string]$text) { Add-Step @{ text = $text } 120 }
function Send-Click($at, [int]$clicks = 1) {
    Add-Step @{ down = $at; clicks = $clicks } 30
    Add-Step @{ up = $at } 150
}
function Send-Stroke($points, [int]$gap = 8, [int]$after = 200) {
    Add-Step @{ down = $points[0] } $gap
    foreach ($p in $points[1..($points.Count - 2)]) { Add-Step @{ move = $p } $gap }
    Add-Step @{ up = $points[-1] } $after
}
function Save-Replay([string]$name, [switch]$Quit) {
    if ($Quit) { $script:t += 300; Add-Step @{ quit = $true } 0 }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject $script:steps.ToArray() -Depth 6 -Compress), $utf8)
    $path
}

# A loop around the word in bytes [s, e) of a block's first row: the left
# half drawn from the word's first character, the right half from the
# character after it, 3 units above and below the row.
function Get-Loop([int]$block, [int]$s, [int]$e, [int]$n = 24) {
    $points = for ($k = 0; $k -le $n; $k++) {
        $a = 2 * [Math]::PI * $k / $n
        $c = [Math]::Cos($a); $dy = [Math]::Round(13 + 16 * [Math]::Sin($a), 3)
        if ($c -lt 0) { At-Char $block $s ([Math]::Round(6 * $c - 2, 3)) $dy } else { At-Char $block $e ([Math]::Round(6 * $c + 2, 3)) $dy }
    }
    , @($points)
}

function New-Data([string]$name) {
    $dir = Join-Path $Data $name
    Copy-Item -Recurse (Join-Path $Data 'seed') $dir
    $dir
}

function Read-Report([string[]]$lines) {
    $snapshots = [Collections.Generic.List[object]]::new()
    foreach ($line in $lines) {
        if ($line -match '^ink snapshot=\d+ strokes=\d+$') { $snapshots.Add([Collections.Generic.List[object]]::new()) }
        elseif ($line -like 'ink-stroke *') { $snapshots[$snapshots.Count - 1].Add((Read-Stroke $line)) }
    }
    [pscustomobject]@{
        Ink = @(foreach ($s in $snapshots) { , $s.ToArray() })
        Pages = @($lines | Where-Object { $_ -like 'pages *' } | ForEach-Object { Read-Placement $_ })
        Steps = @($lines | Where-Object { $_ -like 'replay step=*' })
        # Each stroke drawn, and the first frame of its editor that painted
        # it: 1 is the frame after pen-up, and late=yes says the next press
        # came first.
        Landed = @($lines | Where-Object { $_ -like 'ink-landed *' })
    }
}

# Whether every one of `count` strokes painted in its editor's next frame,
# before the next press.
function Test-Landed($report, [int]$count) {
    $prompt = @($report.Landed | Where-Object { $_ -match ' frames=1 ms=[\d.]+ late=no$' })
    $report.Landed.Count -eq $count -and $prompt.Count -eq $count
}

# Launches with a replay that ends in quit and returns the parsed report.
function Invoke-Flumen([string]$dir, [string]$replay) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in $styleArgs) { $psi.ArgumentList.Add($a) }
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-ink', '--report-pages')) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    # The reports are larger than a pipe's buffer, so they are read while
    # the app runs, or it would block on quit.
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(90000)) { throw "flumen did not quit after $replay" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($stderr.Result.Trim()) { throw "flumen complained: $($stderr.Result)" }
    Read-Report @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

function Find-Snapshot($report, [int]$strokes) {
    $found = @($report.Ink | Where-Object { $_.Count -eq $strokes })
    if ($found.Count -eq 0) { throw "no snapshot with $strokes strokes" }
    , $found[0]
}

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
& "$examples\seed.exe" (Join-Path $Data 'seed') --document 20 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
$seededDump = Get-Dump (Join-Path $Data 'seed')
$texts = Read-Blocks $seededDump
Check ($texts.Count -eq 200 -and (Read-DumpStrokes $seededDump).Count -eq 0) 'the seed is 200 blocks with no ink'

$words = 1..3 | ForEach-Object { , (Find-Word $texts[$_] 0 60) }
New-Replay
Send-Key 'ctrl-d'
for ($i = 0; $i -lt 3; $i++) { Send-Stroke (Get-Loop (1 + $i) $words[$i][0] $words[$i][1]) }
Send-Stroke @(
    (At-Char 1 $words[0][0] 4 13), (At-Char 2 $words[1][0] 4 0), (At-Char 2 $words[1][0] 4 26), (At-Char 3 $words[2][0] 4 13)
)
Send-Stroke @(
    (At-Char 2 0 -60 13), (At-Char 2 0 -12 13), (At-Char 2 0 -20 6), (At-Char 2 0 -12 13), (At-Char 2 0 -20 20)
)
Send-Key 'escape'
Send-Click (At-Char 0 $utf8.GetByteCount($texts[0]) 0 13)
$inserted = 1..5 | ForEach-Object { "Inserted paragraph $_" }
foreach ($line in $inserted) { Send-Key 'enter'; Send-Text $line }
$roadmap = Invoke-Flumen (New-Data 'roadmap') (Save-Replay 'roadmap' -Quit)
$before = Find-Snapshot $roadmap 5
$after = $roadmap.Ink[-1]
$afterDump = Get-Dump (Join-Path $Data 'roadmap')
$afterTexts = Read-Blocks $afterDump
"drawn: "; $before | ForEach-Object { "  $($_.Line)" }
"after five paragraphs: "; $after | ForEach-Object { "  $($_.Line)" }
Check ($after.Count -eq 5) 'five strokes after the insert'
for ($i = 0; $i -lt 3; $i++) {
    $loop = $before[$i]
    Check ($loop.Anchor -eq 'text' -and $loop.Block -eq 1 + $i -and $loop.At -gt $words[$i][0] -and $loop.At -lt $words[$i][1]) "loop $($i + 1) anchors inside '$($words[$i][2])' (block $($loop.Block) at $($loop.At), the word is $($words[$i][0])..$($words[$i][1]))"
}
Check ($before[3].Anchor -eq 'text' -and $before[3].Block -ge 1 -and $before[3].Block -le 3) "the line over three blocks anchors on text, in block $($before[3].Block) at $($before[3].At)"
Check ($before[4].Anchor -eq 'margin' -and $before[4].Block -eq 2 -and $before[4].At -eq 0) "the arrow anchors in the margin at block 2's first character ($($before[4].Anchor) $($before[4].Block):$($before[4].At))"
Check ($afterTexts.Count -eq 205 -and (Compare-Object $afterTexts[1..5] $inserted -SyncWindow 0).Count -eq 0 -and @($afterDump[2..6] | Where-Object { $_ -like 'p *' }).Count -eq 5) 'the dump has the five typed paragraphs below block 0'
$dy = $after[0].Y - $before[0].Y
for ($i = 0; $i -lt 5; $i++) {
    $b = $before[$i]; $a = $after[$i]
    $was = Get-TextAt $texts[$b.Block] $b.At
    $now = Get-TextAt $afterTexts[$a.Block] $a.At
    Check ($a.Seq -eq $b.Seq -and $a.Anchor -eq $b.Anchor -and $a.Block -eq $b.Block + 5 -and $a.At -eq $b.At -and $now -ceq $was) "stroke $($b.Seq) keeps its anchor character '$was' (block $($b.Block) -> $($a.Block), at $($a.At))"
    Check ($a.Rel -eq $b.Rel) "stroke $($b.Seq) keeps its bounds relative to its origin ($($a.Rel))"
    Check ($a.Sheet -eq 1 -and $a.X -eq $b.X -and $a.Y - $b.Y -eq 170) "stroke $($b.Seq) moved down with its text by five paragraphs of 34 units ($($b.Y) -> $($a.Y))"
}
Check ($after[4].X -eq 76 -and $after[4].Right -le 76) "the arrow stays in the left margin (origin x $($after[4].X), right edge $($after[4].Right))"
Check ($after[4].Y -eq $after[1].Y) "the arrow stays beside block 7's first row, where loop 2 sits (y $($after[4].Y))"
Check (Test-Landed $roadmap 5) "on a note page every stroke, the first one included, paints in the frame after pen-up ($($roadmap.Landed -join '; '))"

$reopen = Invoke-Flumen (Join-Path $Data 'roadmap') (& { New-Replay; Save-Replay 'reopen' -Quit })
$same = ($reopen.Ink[0].Line -join "`n") -ceq ($after.Line -join "`n")
Check $same "a second launch's first ink snapshot equals the first launch's last ($($reopen.Ink[0].Count) strokes)"

New-Replay
Send-Key 'ctrl-d'
Send-Click ([ordered]@{ page = 1; x = 400; y = 600 })
$probe = Invoke-Flumen (New-Data 'probe') (Save-Replay 'probe' -Quit)
$break = $probe.Pages[0].Starts[1]
$dot = @((Get-Dump (Join-Path $Data 'probe')) | Where-Object { $_ -like 'stroke *' })
$dotBounds = $probe.Ink[-1][0].Rel -split ','
Check ($dot.Count -eq 1 -and ($dot[0] -split ' ')[7] -eq '1' -and $dotBounds[0] -eq $dotBounds[2] -and $dotBounds[1] -eq $dotBounds[3]) "a click without movement stores a one-point dot ($($dot[0]))"
$word = Find-Word $texts[$break[0]] ($break[1] - 60) ($break[1] - 1) 3 -Last
New-Replay
Send-Key 'ctrl-d'
Send-Stroke (Get-Loop $break[0] $word[0] $word[1])
# Letters pick tools while the draw row is open, so typing leaves it first.
Send-Key 'ctrl-d'
foreach ($ch in 'push push p'.ToCharArray()) { Send-Text "$ch" }
$push = Invoke-Flumen (New-Data 'push') (Save-Replay 'push' -Quit)
$was = Find-Snapshot $push 1
$moved = @($push.Ink | Where-Object { $_.Count -eq 1 -and $_[0].Sheet -eq 2 })
$pushedBy = @($push.Pages | Where-Object { ($_.Starts[1] -join ':') -ne ($break -join ':') }) | Select-Object -First 1
"page 2 starts at $($break -join ':'); looped '$($word[2])' at $($word[0])..$($word[1])"
"  drawn: $($was[0].Line)"
if ($moved.Count) { "  pushed: $($moved[0][0].Line)" }
Check ($was[0].Sheet -eq 1 -and $was[0].Block -eq $break[0]) "the loop starts on sheet 1, in block $($was[0].Block)"
Check ($null -ne $pushedBy -and $pushedBy.Starts[1][0] -eq $break[0] -and $pushedBy.Starts[1][1] -le $word[0]) "character $($pushedBy.Head) pushed the looped row onto page 2 (page 2 now starts at $($pushedBy.Starts[1] -join ':'))"
Check ($moved.Count -ge 1 -and $moved[0][0].Y -eq 76) "the loop moved to sheet 2's first row (origin y $($moved[0][0].Y) on sheet 2)"
Check ($moved[0][0].Rel -eq $was[0].Rel -and $moved[0][0].At -eq $was[0].At -and $moved[0][0].Block -eq $was[0].Block) "its offset from its origin is unchanged ($($moved[0][0].Rel))"
Check ($push.Ink[-1][0].Sheet -eq 2) 'it is still on sheet 2 after the rest of the typing'

$word = Find-Word $texts[2] 0 60
New-Replay
Send-Key 'ctrl-d'
Send-Stroke (Get-Loop 2 $word[0] $word[1])
Send-Key 'escape'
Send-Click (At-Char 2 ($word[0] + 2) 1 13) 2
Send-Key 'backspace'
Send-Key 'ctrl-z'
$delete = Invoke-Flumen (New-Data 'delete') (Save-Replay 'delete' -Quit)
$deleteDump = Get-Dump (Join-Path $Data 'delete')
$selected = @($delete.Pages | Where-Object { $_.Anchor -eq "2:$($word[0])" -and $_.Head -eq "2:$($word[1])" })
"looped '$($word[2])' at $($word[0])..$($word[1])"
$delete.Ink | Select-Object -Skip 1 | ForEach-Object { "  $($_[0].Line)" }
Check ($delete.Ink.Count -eq 4) "drawing, deleting, and undoing gave three ink snapshots after the empty one ($($delete.Ink.Count - 1))"
Check ($selected.Count -ge 1) "the double-click selected the word ($($word[0])..$($word[1]))"
$drawn = $delete.Ink[1][0]; $moved = $delete.Ink[2][0]; $back = $delete.Ink[3][0]
Check ($drawn.At -gt $word[0] -and $drawn.At -lt $word[1]) "the loop anchors inside the word (at $($drawn.At))"
Check ($moved.At -eq $word[0] -and $moved.Block -eq 2) "after the delete the loop sits at the deletion point (at $($moved.At))"
Check ($back.Line -ceq $drawn.Line) 'one Ctrl+Z puts the loop back exactly'
Check ((Compare-Object (Read-Blocks $deleteDump) $texts -SyncWindow 0).Count -eq 0) 'and the word back: the text is the seeded text'
Check ((Read-DumpStrokes $deleteDump).Count -eq 1 -and (Read-DumpStrokes $deleteDump)[0].At -eq $drawn.At) 'the stored stroke is at its first place'

$w1 = Find-Word $texts[1] 0 60; $w2 = Find-Word $texts[2] 0 60
New-Replay
Send-Click (At-Char 3 0 1 13)
Send-Key 'ctrl-d'
Send-Stroke (Get-Loop 1 $w1[0] $w1[1])
Send-Key 'ctrl-d'
Send-Text 'abc'
Send-Key 'ctrl-d'
Send-Stroke (Get-Loop 2 $w2[0] $w2[1])
Send-Key 'ctrl-d'
Send-Text 'de'
1..4 | ForEach-Object { Send-Key 'ctrl-z' }
1..4 | ForEach-Object { Send-Key 'ctrl-y' }
$history = Invoke-Flumen (New-Data 'history') (Save-Replay 'history' -Quit)
$historyDump = Get-Dump (Join-Path $Data 'history')
$counts = @($history.Ink | ForEach-Object { $_.Count }) -join ','
# The caret between undo steps; a frame may also land between two typed
# characters, so heads in the middle of a typed run are left out.
$heads = @($history.Pages | Where-Object { $_.Head -in '0:0', '3:0', '3:3', '3:5' } | ForEach-Object -Begin { $last = $null } -Process {
        if ($_.Head -ne $last) { $_.Head }
        $last = $_.Head
    }) -join ','
"ink snapshots by stroke count: $counts"
"caret heads between steps: $heads"
Check ($counts -eq '0,1,2,1,0,1,2') 'the strokes go 1, 2, then back to 0 and up to 2 again'
Check ($heads -eq '0:0,3:0,3:3,3:5,3:3,3:0,3:3,3:5') 'the typing goes 3, 5, then back to 0 and up to 5 again'
Check (($history.Ink[5].Line -join "`n") -ceq ($history.Ink[1].Line -join "`n") -and ($history.Ink[6].Line -join "`n") -ceq ($history.Ink[2].Line -join "`n")) 'redo puts each stroke back where it was drawn'
$historyTexts = Read-Blocks $historyDump
Check ($historyTexts[3] -ceq "abcde$($texts[3])" -and (Read-DumpStrokes $historyDump).Count -eq 2) 'the dump holds both strokes and the typed text'

# A shallow V from the caret of a block's first character, 60 wide, so
# simplification keeps its three points.
function Get-Vee([int]$block, [double]$dy) { , @((At-Char $block 0 0 $dy), (At-Char $block 0 30 ($dy + 4)), (At-Char $block 0 60 $dy)) }
function Send-Three {
    Send-Key 'ctrl-d'
    Send-Stroke (Get-Vee 1 13); Send-Stroke (Get-Vee 1 39); Send-Stroke (Get-Vee 2 13)
}
# A loop around the two Vees in block 1 and nothing else.
function Send-Lasso {
    Send-Stroke @((At-Char 1 0 -12 2), (At-Char 1 0 72 2), (At-Char 1 0 72 50), (At-Char 1 0 -12 50), (At-Char 1 0 -12 3))
}

New-Replay
Send-Key 'ctrl-d'
Send-Stroke (Get-Vee 1 13); Send-Stroke (Get-Vee 1 39); Send-Stroke (Get-Vee 1 65)
Send-Action 'SelectStrokeEraser'
Send-Stroke @((At-Char 1 0 20 5), (At-Char 1 0 20 25), (At-Char 1 0 20 45))
Send-Key 'ctrl-z'
$erase = Invoke-Flumen (New-Data 'erase') (Save-Replay 'erase' -Quit)
"ink snapshots by stroke count: $(Get-Counts $erase)"
Check ((Get-Counts $erase) -eq '0,1,2,3,1,3') 'one stroke-eraser drag removed two strokes in one step, and one Ctrl+Z brought both back'
Check ($erase.Ink[4][0].Seq -eq 2) "the stroke the drag passed 20 units from stays (seq $($erase.Ink[4][0].Seq))"
Check (($erase.Ink[5].Line -join "`n") -ceq ($erase.Ink[3].Line -join "`n")) 'the undone strokes are back exactly where they were'
Check ((Read-DumpStrokes (Get-Dump (Join-Path $Data 'erase'))).Count -eq 3) 'the dump holds all three'

# A line 100 units long over block 1's first row, cut by a drag down
# through x 50, then undone and redone, then a drag over block 5 that
# touches nothing, then one more Ctrl+Z.
New-Replay
Send-Key 'ctrl-d'
Send-Stroke @((At-Char 1 0 0 13), (At-Char 1 0 50 13), (At-Char 1 0 100 13))
Send-Action 'SelectEraser'
Send-Stroke @((At-Char 1 0 50 -10), (At-Char 1 0 50 13), (At-Char 1 0 50 36), (At-Char 1 0 50 40))
Send-Key 'ctrl-z'
Send-Key 'ctrl-y'
Send-Stroke @((At-Char 5 0 50 0), (At-Char 5 0 50 13), (At-Char 5 0 50 26))
Send-Key 'ctrl-z'
$part = Invoke-Flumen (New-Data 'erase-part') (Save-Replay 'erase-part' -Quit)
$sorted = { param($s) (@($s | Sort-Object X, { $_.Numbers[2] } | ForEach-Object { $_.Line }) -join "`n") }
"ink snapshots by stroke count: $(Get-Counts $part)"
$part.Ink | Select-Object -Skip 1 | ForEach-Object { "  $(($_ | ForEach-Object { $_.Line }) -join ' | ')" }
Check ((Get-Counts $part) -eq '0,1,2,1,2,1') 'the eraser cut the line into two, Ctrl+Z made it one, Ctrl+Y two, and after a drag that touched nothing one Ctrl+Z made it one again'
if ($part.Ink.Count -ge 4) {
    $whole = $part.Ink[1][0]
    $pieces = @($part.Ink[2] | Sort-Object { $_.Numbers[2] })
    $l = $whole.Numbers[2]
    Check ($pieces.Count -eq 2 -and @($pieces | Where-Object { $_.Seq -eq $whole.Seq -and $_.Anchor -eq $whole.Anchor -and $_.Block -eq $whole.Block -and $_.At -eq $whole.At -and $_.Sheet -eq $whole.Sheet -and $_.X -eq $whole.X -and $_.Y -eq $whole.Y }).Count -eq 2) "both pieces keep the line's seq $($whole.Seq), anchor $($whole.Anchor) $($whole.Block):$($whole.At), and origin $($whole.X),$($whole.Y)"
    $ends = if ($pieces.Count -eq 2) { @(($pieces[0].Numbers[2] - $l), ($pieces[0].Numbers[4] - $l), ($pieces[1].Numbers[2] - $l), ($pieces[1].Numbers[4] - $l)) } else { @() }
    Check ($ends.Count -eq 4 -and [Math]::Abs($ends[0]) -le 0.02 -and [Math]::Abs($ends[1] - 44) -le 0.02 -and [Math]::Abs($ends[2] - 56) -le 0.02 -and [Math]::Abs($ends[3] - 100) -le 0.02) "they run from the line's start to 6 before the drag at 50, and from 6 after it to the line's end ($($ends -join ', '))"
    Check ($part.Ink[2].Count -eq 2 -and ($part.Ink[3].Line -join "`n") -ceq $whole.Line) 'after the cut, the undo brought the one line back exactly'
    Check ($part.Ink[4].Count -eq 2 -and (& $sorted $part.Ink[4]) -ceq (& $sorted $part.Ink[2])) 'the redo brought the same two pieces back'
}
$partDump = Read-DumpStrokes (Get-Dump (Join-Path $Data 'erase-part'))
Check ($partDump.Count -eq 1 -and $partDump[0].Seq -eq 0) "after the last Ctrl+Z the dump holds the one line ($($partDump.Line -join '; '))"
$cutDir = New-Data 'erase-part-cut'
$cutReplay = & {
    New-Replay
    Send-Key 'ctrl-d'
    Send-Stroke @((At-Char 1 0 0 13), (At-Char 1 0 50 13), (At-Char 1 0 100 13))
    Send-Action 'SelectEraser'
    Send-Stroke @((At-Char 1 0 50 -10), (At-Char 1 0 50 13), (At-Char 1 0 50 36), (At-Char 1 0 50 40))
    Save-Replay 'erase-part-cut' -Quit
}
$cut = Invoke-Flumen $cutDir $cutReplay
$cutReopen = Invoke-Flumen $cutDir (& { New-Replay; Save-Replay 'erase-part-cut-reopen' -Quit })
$cutDump = Read-DumpStrokes (Get-Dump $cutDir)
Check ($cutReopen.Ink[0].Count -eq 2 -and (& $sorted $cutReopen.Ink[0]) -ceq (& $sorted $cut.Ink[-1])) "a reopen after a cut shows the same two pieces ($(($cutReopen.Ink[0] | ForEach-Object { $_.Line }) -join ' | '))"
Check ($cutDump.Count -eq 2 -and @($cutDump | Where-Object { $_.Seq -eq 0 }).Count -eq 2) "the dump stores both pieces with the line's seq ($($cutDump.Line -join '; '))"

# The same line and drag with the eraser at bold, then a pen stroke over
# block 2.
New-Replay
Send-Key 'ctrl-d'
Send-Stroke @((At-Char 1 0 0 13), (At-Char 1 0 50 13), (At-Char 1 0 100 13))
Send-Action 'SelectEraser'
Send-Action 'WidthBold'
Send-Stroke @((At-Char 1 0 50 -10), (At-Char 1 0 50 13), (At-Char 1 0 50 36), (At-Char 1 0 50 40))
Send-Action 'SelectPen'
Send-Stroke (Get-Vee 2 13)
$bold = Invoke-Flumen (New-Data 'erase-bold') (Save-Replay 'erase-bold' -Quit)
"ink snapshots by stroke count: $(Get-Counts $bold)"
Check ((Get-Counts $bold) -eq '0,1,2,3') "the bold eraser cut the line into two, and the pen drew one more ($(Get-Counts $bold))"
if ($bold.Ink.Count -ge 3) {
    $l = $bold.Ink[1][0].Numbers[2]
    $pieces = @($bold.Ink[2] | Sort-Object { $_.Numbers[2] })
    $ends = if ($pieces.Count -eq 2) { @(($pieces[0].Numbers[4] - $l), ($pieces[1].Numbers[2] - $l)) } else { @() }
    Check ($ends.Count -eq 2 -and [Math]::Abs($ends[0] - 38) -le 0.02 -and [Math]::Abs($ends[1] - 62) -le 0.02) "the pieces end 12 before and 12 after the drag at 50 ($($ends -join ', '))"
}
$boldDump = Read-DumpStrokes (Get-Dump (Join-Path $Data 'erase-bold'))
$penWidth = @($boldDump | Where-Object { $_.Seq -ne 0 } | ForEach-Object { ($_.Line -split ' ')[5] }) -join ', '
Check ($penWidth -eq 'medium') "sizing the eraser left the pen at medium: the stroke after it stores $penWidth"

New-Replay
Send-Three
Send-Action 'SelectLasso'
Send-Lasso
Add-Step @{ down = (At-Char 1 0 30 17) } 8
Add-Step @{ move = (At-Char 1 0 30 40) } 8
Add-Step @{ move = (At-Char 6 0 30 17) } 8
Add-Step @{ up = (At-Char 6 0 30 17) } 300
$moveReplay = $script:steps.ToArray()
$move = Invoke-Flumen (New-Data 'move') (Save-Replay 'move' -Quit)
$script:steps = [Collections.Generic.List[object]]::new($moveReplay); $script:t = $moveReplay[-1].at + 300
Send-Key 'ctrl-z'
$undo = Invoke-Flumen (New-Data 'move-undo') (Save-Replay 'move-undo' -Quit)
New-Replay
Send-Key 'ctrl-d'
Send-Stroke (Get-Vee 6 13); Send-Stroke (Get-Vee 6 39)
$there = Invoke-Flumen (New-Data 'drawn-there') (Save-Replay 'drawn-there' -Quit)
$drawn = $move.Ink[3]; $moved = $move.Ink[-1]; $control = $there.Ink[-1]
"drawn: "; $drawn | ForEach-Object { "  $($_.Line)" }
"moved: "; $moved | ForEach-Object { "  $($_.Line)" }
"drawn on block 6: "; $control | ForEach-Object { "  $($_.Line)" }
Check ((Get-Counts $move) -eq '0,1,2,3,3') "the move changed the three strokes' snapshot once ($(Get-Counts $move))"
Check ($moved[0].Anchor -eq 'text' -and $moved[0].Block -eq 6 -and $moved[1].Anchor -eq 'text' -and $moved[1].Block -eq 6) "both moved strokes anchor on text in block 6, a paragraph (at $($moved[0].At) and $($moved[1].At))"
Check ((Test-SamePlace $moved[0] $control[0]) -and (Test-SamePlace $moved[1] $control[1])) 'each sits exactly where the same stroke drawn there sits: same anchor, origin, and bounds'
$keptApart = for ($i = 2; $i -lt 6; $i++) { [Math]::Abs(($moved[0].Numbers[$i] - $moved[1].Numbers[$i]) - ($drawn[0].Numbers[$i] - $drawn[1].Numbers[$i])) -le 0.011 }
Check (-not ($keptApart -contains $false)) 'they moved together: their bounds keep their distance apart'
Check ($moved[2].Line -ceq $drawn[2].Line) 'the stroke outside the loop did not move'
$movedDump = Read-DumpStrokes (Get-Dump (Join-Path $Data 'move'))
$controlDump = Read-DumpStrokes (Get-Dump (Join-Path $Data 'drawn-there'))
$firstPoint = { param($line) $p = ($line -split ' ')[-1] -split ','; @((Read-Number $p[0]), (Read-Number $p[1])) }
$dumpSame = for ($i = 0; $i -lt 2; $i++) {
    $a = $movedDump[$i]; $b = $controlDump[$i]
    $pa = & $firstPoint $a.Line; $pb = & $firstPoint $b.Line
    $a.Anchor -eq 'text' -and $a.Block -eq 6 -and $a.At -eq $moved[$i].At -and (($a.Line -split ' ')[5..7] -join ' ') -eq (($b.Line -split ' ')[5..7] -join ' ') -and $a.Anchor -eq $b.Anchor -and $a.Block -eq $b.Block -and $a.At -eq $b.At -and [Math]::Abs($pa[0] - $pb[0]) -le 0.01 -and [Math]::Abs($pa[1] - $pb[1]) -le 0.01
}
Check (-not ($dumpSame -contains $false)) "the dump stores both at their new anchors, as drawing them there would ($($movedDump[0].Line); $($movedDump[1].Line))"
Check ((Get-Counts $undo) -eq '0,1,2,3,3,3') "one Ctrl+Z after the move is one more snapshot ($(Get-Counts $undo))"
Check (($undo.Ink[-1].Line -join "`n") -ceq ($drawn.Line -join "`n")) 'and it puts both strokes back exactly'
$undoDump = Read-DumpStrokes (Get-Dump (Join-Path $Data 'move-undo'))
Check ((@($undoDump | ForEach-Object { "$($_.Anchor) $($_.Block) $($_.At)" }) -join ',') -eq (@($drawn | ForEach-Object { "$($_.Anchor) $($_.Block) $($_.At)" }) -join ',')) 'the dump after the undo has the drawn anchors'

New-Replay
Send-Three
Send-Action 'SelectLasso'
Send-Lasso
Send-Key 'delete'
Send-Key 'ctrl-z'
Send-Lasso
Send-Key 'escape'
Send-Key 'delete'
Send-Key 'escape'
Send-Click (At-Char 2 3 0 13)
$lassoDelete = Invoke-Flumen (New-Data 'lasso-delete') (Save-Replay 'lasso-delete' -Quit)
$deleteTexts = Read-Blocks (Get-Dump (Join-Path $Data 'lasso-delete'))
"ink snapshots by stroke count: $(Get-Counts $lassoDelete)"
Check ((Get-Counts $lassoDelete) -eq '0,1,2,3,1,3') 'Delete removed the two lassoed strokes in one step, and one Ctrl+Z brought them back'
Check ($lassoDelete.Ink[4][0].Seq -eq 2 -and ($lassoDelete.Ink[5].Line -join "`n") -ceq ($lassoDelete.Ink[3].Line -join "`n")) 'the stroke outside the loop stayed, and the undo restored the others exactly'
Check ($deleteTexts[0] -ceq $texts[0].Substring(1) -and (Compare-Object $deleteTexts[1..199] $texts[1..199] -SyncWindow 0).Count -eq 0) 'Delete with strokes selected edited no text; after Esc dropped the selection, Delete deleted one character at the caret'
Check ($lassoDelete.Pages[-1].Head -eq '2:3' -and $lassoDelete.Ink[-1].Count -eq 3) "a second Esc left draw mode: the click put the caret at $($lassoDelete.Pages[-1].Head) and drew nothing"

New-Replay
Send-Three
Send-Action 'SelectLasso'
Send-Lasso
Send-Key 'right'
Send-Key 'delete'
$boundKey = Invoke-Flumen (New-Data 'bound-key') (Save-Replay 'bound-key' -Quit)
$boundTexts = Read-Blocks (Get-Dump (Join-Path $Data 'bound-key'))
Check ($boundKey.Ink[-1].Count -eq 3) "Right dropped the selection, so the next Delete removed no stroke ($($boundKey.Ink[-1].Count) left)"
Check ($boundTexts[0] -ceq ($texts[0].Substring(0, 1) + $texts[0].Substring(2)) -and (Compare-Object $boundTexts[1..199] $texts[1..199] -SyncWindow 0).Count -eq 0) 'and that Delete deleted the character after the moved caret'

New-Replay
Send-Key 'ctrl-d'
Send-Action 'WidthFine'; Send-Action 'ColorRed'
Send-Stroke (Get-Vee 1 13)
Send-Action 'WidthBold'; Send-Action 'ColorBlue'
Send-Stroke (Get-Vee 2 13)
$styles = Invoke-Flumen (New-Data 'styles') (Save-Replay 'styles' -Quit)
$stylesDump = Read-DumpStrokes (Get-Dump (Join-Path $Data 'styles'))
$kinds = @($stylesDump | ForEach-Object { ($_.Line -split ' ')[5..6] -join ' ' }) -join ', '
Check ($kinds -eq 'fine red, bold blue') "the strokes store the chosen width and colour ($kinds)"
$stylesReopen = Invoke-Flumen (Join-Path $Data 'styles') (& { New-Replay; Save-Replay 'styles-reopen' -Quit })
$reopenDump = Read-DumpStrokes (Get-Dump (Join-Path $Data 'styles'))
Check (($stylesReopen.Ink[0].Line -join "`n") -ceq ($styles.Ink[-1].Line -join "`n") -and ($reopenDump.Line -join "`n") -ceq ($stylesDump.Line -join "`n")) 'they survive a reopen: the same ink snapshot and the same stored lines'

# A note with no blocks, as an empty note space and a new PDF's marks are,
# once kept the ink it opened with until a second stroke changed it, so the
# first stroke showed only after the second. Three strokes on an empty note
# space, each well before the next press.
$empty = Join-Path $Data 'empty-space'
& "$examples\seed.exe" $empty --canvas 0 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seeding the empty note space failed' }
New-Replay
Add-Step @{ wait = 'bar-draw' } 400
Send-Key 'ctrl-d'
foreach ($y in 300, 400, 500) {
    Send-Stroke @([ordered]@{ x = 300; y = $y }, [ordered]@{ x = 340; y = $y + 12 }, [ordered]@{ x = 380; y = $y + 4 }, [ordered]@{ x = 420; y = $y + 20 }) 8 400
}
$emptyRun = Invoke-Flumen $empty (Save-Replay 'empty-space' -Quit)
Check (Test-Landed $emptyRun 3) "on an empty note space every stroke, the first one included, paints in the frame after pen-up ($($emptyRun.Landed -join '; '))"

# The same on a note page after zooming in and after Split went on and off.
New-Replay
Send-Key 'ctrl-='; Send-Key 'ctrl-='
Send-Key 'ctrl-d'
Send-Stroke (Get-Vee 1 13) 8 400
Add-Step @{ key = 'ctrl-\' } 400; Add-Step @{ key = 'ctrl-\' } 400
Send-Stroke (Get-Vee 2 13) 8 400
Add-Step @{ key = 'ctrl-\' } 400
Send-Stroke (Get-Vee 3 13) 8 400
$zoomed = Invoke-Flumen (New-Data 'zoomed') (Save-Replay 'zoomed' -Quit)
Check (Test-Landed $zoomed 3) "on a note page zoomed in, after Split went on and off, and in a split pane, each stroke paints in the frame after pen-up ($($zoomed.Landed -join '; '))"

New-Replay
Send-Key 'ctrl-d'
$ups = @()
for ($i = 0; $i -lt 8; $i++) {
    $w = Find-Word $texts[1 + $i] 0 60 3
    Send-Stroke (Get-Loop (1 + $i) $w[0] $w[1]) 4 300
    $ups += $script:steps.Count - 1
}
$killReplay = Save-Replay 'kill'

# The kill must land while the last stroke still waits in autosave. When this
# PC stalls the script or the app past that window, the scenario didn't happen,
# so it runs again instead of judging the app on it.
function Invoke-Kill([int]$attempt) {
    $dir = New-Data "kill-$attempt"
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in $styleArgs) { $psi.ArgumentList.Add($a) }
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $killReplay)) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $upAt = @{}
    $killedAt = $null
    try {
        while ($null -eq $killedAt) {
            $read = $p.StandardOutput.ReadLineAsync()
            if (-not $read.Wait(60000) -or $null -eq $read.Result) { throw 'the replay stopped before its last stroke' }
            if ($read.Result -match '^replay step=(\d+) up unix-ms=(\d+)$') {
                $upAt[[int]$Matches[1]] = [long]$Matches[2]
                if ([int]$Matches[1] -eq $ups[-1]) {
                    Stop-Process -Id $p.Id -Force
                    $killedAt = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
                }
            }
        }
        $p.WaitForExit(5000) | Out-Null
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    @{
        Dir = $dir
        SinceLast = $killedAt - $upAt[$ups[-1]]
        Safe = @($ups | Where-Object { $killedAt - $upAt[$_] -gt 150 }).Count
    }
}

$kill = $null
for ($attempt = 1; $attempt -le 3; $attempt++) {
    $try = Invoke-Kill $attempt
    "kill attempt ${attempt}: $($try.SinceLast) ms after the last stroke, $($try.Safe) strokes older than 150 ms"
    if ($try.SinceLast -lt 100 -and $try.Safe -ge 1) { $kill = $try; break }
}
Check ($null -ne $kill) 'a kill landed inside the last stroke''s autosave window within three attempts'
if ($null -eq $kill) { $kill = $try }
$killDir = $kill.Dir
$safe = $kill.Safe
$db = & "$examples\check_db.exe" $killDir
Check ($LASTEXITCODE -eq 0 -and $db -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the killed app's database is clean ($db)"
$killDump = Get-Dump $killDir
$kept = Read-DumpStrokes $killDump
"killed $($kill.SinceLast) ms after the last stroke; $($kept.Count) of 8 strokes stored"
Check ($kept.Count -ge $safe -and ((@($kept | ForEach-Object { $_.Seq }) -join ',') -eq ((0..($kept.Count - 1)) -join ','))) "every stroke older than 150 ms is stored, in order ($($kept.Count) stored, $safe old enough)"
Check ((Compare-Object (Read-Blocks $killDump) $texts -SyncWindow 0).Count -eq 0) 'the text is untouched'

if ($script:failures -gt 0) { "check-ink failed: $script:failures of $($script:passes + $script:failures) checks"; exit 1 }
"check-ink passed: $script:passes checks"
