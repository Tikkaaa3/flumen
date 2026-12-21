# The smoke check of boxes and connectors, in the running app, about ten steps
# on the main path: a drag from a box's handle that lands on empty canvas opens
# a menu, which a press away closes making nothing, one that lands on its own box
# cancels, and one onto another box connects them; the menu's Box makes a box
# already joined, as one undo step, and Esc closes it making nothing; moving, resizing, and typing in a box keep the connection on its sides;
# colour, arrowheads, label, and a border change from the keyboard; deleting a
# box takes its connections and one undo brings both back; a connection is
# made, picked, and removed from the keyboard alone; a restart finds the same
# connections; and the note space exports as a JSON Canvas file. Step 1b
# walks the pointer out to a box's handles in small steps, and a drag out to
# its target's handle, and the handles and the target must stay all the way.
#   pwsh -File scripts/check-connections.ps1
# It sends no input through Windows and never takes the foreground. Every
# launch passes --no-activate and --no-companion, drives the editor with
# --replay, and reads the view from --report-canvas.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-connections')
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$invariant = [Globalization.CultureInfo]::InvariantCulture
$utf8 = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = $utf8

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}
function Num([string]$s) { [double]::Parse($s, $invariant) }
function Near([double]$a, [double]$b) { [Math]::Abs($a - $b) -le 0.02 }

# Each snapshot in order, with the boxes and the wiring in force at it.
function Read-Report([string[]]$lines) {
    $n = '(-?[\d.]+)'
    $snaps = [Collections.Generic.List[object]]::new()
    $boxes = @(); $lines2 = @(); $picked = '-'; $borders = ''
    foreach ($line in $lines) {
        if ($line -match "^canvas snapshot=\d+ view=$n,$n zoom=$n size=\S+ pointer=(\w+) boxes=\d+ caret=\S+ picked=(\S+) ") {
            $snaps.Add([pscustomobject]@{
                    X = Num $Matches[1]; Y = Num $Matches[2]; Zoom = Num $Matches[3]; Pointer = $Matches[4]; Picked = $Matches[5]
                    Boxes = $null; Lines = $null; Line = '-'; Borders = ''
                    Handles = [Collections.Generic.List[object]]::new()
                })
        } elseif ($line -match '^canvas-connectors boxes=(\S+) target=(\S+)$') {
            $snaps[-1].Handles.Add([pscustomobject]@{ Boxes = @(if ($Matches[1] -ne '-') { $Matches[1] -split ',' | ForEach-Object { [int]$_ } }); Target = $Matches[2] })
        } elseif ($line -match "^canvas-box seq=(\d+) id=\S+ origin=$n,$n width=$n height=$n ") {
            if ($null -eq $snaps[-1].Boxes) { $snaps[-1].Boxes = [Collections.Generic.List[object]]::new() }
            $snaps[-1].Boxes.Add([pscustomobject]@{ Seq = [int]$Matches[1]; X = Num $Matches[2]; Y = Num $Matches[3]; W = Num $Matches[4]; H = Num $Matches[5] })
        } elseif ($line -match '^canvas-wiring connections=(\d+) picked=(\S+) borders=(\S*)$') {
            $snaps[-1].Lines = [Collections.Generic.List[object]]::new()
            $snaps[-1].Line = $Matches[2]; $snaps[-1].Borders = $Matches[3]
        } elseif ($line -match "^canvas-connection seq=(\d+) from=(\d+):(\w+):(\w+) to=(\d+):(\w+):(\w+) tint=(\w+) start=$n,$n end=$n,$n label=`"(.*)`"$") {
            $snaps[-1].Lines.Add([pscustomobject]@{
                    Seq = [int]$Matches[1]; From = [int]$Matches[2]; FromSide = $Matches[3]; FromHead = $Matches[4]
                    To = [int]$Matches[5]; ToSide = $Matches[6]; ToHead = $Matches[7]; Tint = $Matches[8]
                    SX = Num $Matches[9]; SY = Num $Matches[10]; EX = Num $Matches[11]; EY = Num $Matches[12]; Label = $Matches[13]
                })
        }
    }
    foreach ($s in $snaps) {
        if ($null -eq $s.Boxes) { $s.Boxes = $boxes } else { $s.Boxes = $s.Boxes.ToArray(); $boxes = $s.Boxes }
        if ($null -eq $s.Lines) { $s.Lines = $lines2; $s.Line = $picked; $s.Borders = $borders }
        else { $s.Lines = $s.Lines.ToArray(); $lines2 = $s.Lines; $picked = $s.Line; $borders = $s.Borders }
    }
    $snaps.ToArray()
}

function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 120) {
    $t = 300
    $timed = foreach ($s in $steps) { $s.at = $t; $t += $gap; $s }
    $timed = @($timed) + @{ at = $t + 400; quit = $true }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
    $path
}

function Invoke-Flumen([string]$name, [object[]]$steps) {
    $replay = Save-Replay $name $steps
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    # The notes bar starts folded since M19a. These replays click its rows, so
    # each launch starts as someone who left it open, keeping the saved tabs.
    $barFile = Join-Path $dir 'tabs.json'
    & { New-Item -ItemType Directory -Force $dir | Out-Null
        $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
        $saved['notes_bar'] = $true
        [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-canvas')) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $out = $p.StandardOutput.ReadToEndAsync()
    $err = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(90000)) { throw "flumen did not quit after $name" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($err.Result.Trim()) { throw "flumen complained in ${name}: $($err.Result)" }
    Read-Report @($out.Result -split "`r?`n" | Where-Object { $_ })
}

function Key([string]$key) { @{ key = $key } }
function Move-To([double]$x, [double]$y) { @{ move = @{ x = $x; y = $y } } }
function Down([double]$x, [double]$y) { @{ down = @{ x = $x; y = $y } } }
function Up([double]$x, [double]$y) { @{ up = @{ x = $x; y = $y } } }

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$dir = Join-Path $Data 'space'
& "$examples\seed.exe" $dir --canvas 3 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }

# Where the seed put its three boxes, in the view's pixels. Each is a card,
# whose frame reaches 16 units past its text at the sides and 20 above and
# below, and its handles sit around that frame.
$first = @(Invoke-Flumen 'look' @())[-1]
$padX = 16; $padY = 20
$view = { param($b) [pscustomobject]@{
        Left = ($b.X - $padX - $first.X) * $first.Zoom; Top = ($b.Y - $padY - $first.Y) * $first.Zoom
        Right = ($b.X + $b.W + $padX - $first.X) * $first.Zoom; Bottom = ($b.Y + $b.H + $padY - $first.Y) * $first.Zoom
        MidX = ($b.X + $b.W / 2 - $first.X) * $first.Zoom; MidY = ($b.Y + $b.H / 2 - $first.Y) * $first.Zoom
    } }
$a = & $view ($first.Boxes | Where-Object Seq -eq 0)
$b = & $view ($first.Boxes | Where-Object Seq -eq 1)
$clear = ($first.Boxes | ForEach-Object { (& $view $_).Bottom } | Measure-Object -Maximum).Maximum + 70
$handle = @(($a.Right + 17), $a.MidY)

# 1. Two drags that cancel, then one that connects.
$drag = { param($toX, $toY) @((Move-To $a.MidX $a.MidY), (Move-To $handle[0] $handle[1]), (Down $handle[0] $handle[1]), (Move-To ($handle[0] + 30) ($handle[1] + 30)), (Move-To $toX $toY), (Up $toX $toY)) }
$run = Invoke-Flumen 'connect' (@(& $drag ($a.Left + 40) $clear) + @(& $drag $a.MidX $a.MidY) + @(& $drag $b.MidX $b.MidY))
$end = $run[-1]
# A connection's seq counts on from the boxes', so the first one here is 3.
Check ($end.Lines.Count -eq 1 -and $end.Boxes.Count -eq 3) "a drop on empty canvas opens its menu, which the next press closes making nothing, a drop on its own box makes nothing, and a drop on another box makes one connection ($($end.Lines.Count) lines, $($end.Boxes.Count) boxes)"
$c = $end.Lines[0]
Check ($c.From -eq 0 -and $c.FromSide -eq 'right' -and $c.FromHead -eq 'none' -and $c.To -eq 1 -and $c.ToHead -eq 'arrow') "it leaves by the handle's side with one arrowhead, at its end ($($c.FromSide) to $($c.ToSide))"
Check ($end.Line -eq "$($c.Seq)" -and $end.Pointer -eq 'line') "the new connection is picked ($($end.Pointer) $($end.Line))"

function Test-Attached($snap, [string]$what) {
    foreach ($l in $snap.Lines) {
        $from = $snap.Boxes | Where-Object Seq -eq $l.From
        $to = $snap.Boxes | Where-Object Seq -eq $l.To
        # A line ends on its box's painted frame: a card's reaches $padX past
        # its text at the sides and $padY above and below. An end with an
        # arrowhead has its tip 2 units out from the frame (HEAD_GAP).
        $point = { param($box, $side, $head)
            $gap = if ($head -and $head -ne 'none') { 2 } else { 0 }
            $l = $box.X - $padX - $gap; $r = $box.X + $box.W + $padX + $gap; $t = $box.Y - $padY - $gap; $b = $box.Y + $box.H + $padY + $gap
            switch ($side) {
                'top' { @((($l + $r) / 2), $t) } 'bottom' { @((($l + $r) / 2), $b) }
                'left' { @($l, (($t + $b) / 2)) } default { @($r, (($t + $b) / 2)) } } }
        $s = & $point $from $l.FromSide $l.FromHead; $e = & $point $to $l.ToSide $l.ToHead
        # Lines that meet one side of a box are spread along it (M30), so
        # an end that shares its side may sit anywhere along that side.
        $shared = { param($box, $side)
            @($snap.Lines | ForEach-Object { if ($_.From -eq $box.Seq -and $_.FromSide -eq $side) { 1 }; if ($_.To -eq $box.Seq -and $_.ToSide -eq $side) { 1 } }).Count -gt 1 }
        $along = { param($x, $y, $p, $box, $side)
            if (-not (& $shared $box $side)) { return (Near $x $p[0]) -and (Near $y $p[1]) }
            if ($side -eq 'top' -or $side -eq 'bottom') { (Near $y $p[1]) -and $x -ge $box.X - $padX -and $x -le $box.X + $box.W + $padX }
            else { (Near $x $p[0]) -and $y -ge $box.Y - $padY -and $y -le $box.Y + $box.H + $padY } }
        if (-not ((& $along $l.SX $l.SY $s $from $l.FromSide) -and (& $along $l.EX $l.EY $e $to $l.ToSide))) {
            Check $false "$what`: connection $($l.Seq) is off its sides ($($l.SX),$($l.SY) to $($l.EX),$($l.EY), its sides at $($s -join ',') and $($e -join ','))"
            return
        }
    }
    Check $true "$what`: every connection is on its sides"
}
Test-Attached $end 'after connecting'

# 1a. A drop on empty canvas, on a note space of its own: Esc closes the menu
# making nothing, and Box makes a box there, joined, with the caret in it,
# which two undos take back: its text, then the box with its line.
$main = $dir
$dir = Join-Path $Data 'join'
& "$examples\seed.exe" $dir --canvas 3 | Out-Null
$escaped = Invoke-Flumen 'join-escape' (@(& $drag ($a.Left + 40) $clear) + @(@{ wait = 'menu-join-box' }, (Key 'escape')))
Check ($escaped[-1].Lines.Count -eq 0 -and $escaped[-1].Boxes.Count -eq 3) "Esc closes the menu a drop on empty canvas opens, and makes nothing ($($escaped[-1].Lines.Count) lines, $($escaped[-1].Boxes.Count) boxes)"
$joined = Invoke-Flumen 'join' (@(& $drag ($a.Left + 40) $clear) + @(@{ wait = 'menu-join-box' }, @{ click = 'menu-join-box' }, @{ text = 'Next' }, (Key 'escape'), (Key 'ctrl-z'), (Key 'ctrl-z')))
$made = @($joined | Where-Object { $_.Boxes.Count -eq 4 -and $_.Pointer -eq 'selected' })[-1]
Check ($null -ne $made -and $made.Lines.Count -eq 1 -and $made.Lines[0].From -eq 0 -and $made.Lines[0].To -eq 3) "Box makes a box where the line was let go, joined from the handle's box, and Esc after typing picks it ($(if ($made) { "$($made.Lines.Count) lines, from $($made.Lines[0].From) to $($made.Lines[0].To)" } else { 'never 4 boxes picked' }))"
if ($made) { Test-Attached $made 'after making a joined box' }
Check ($joined[-1].Boxes.Count -eq 3 -and $joined[-1].Lines.Count -eq 0) "two undos take back its text, then the box and its line together ($($joined[-1].Boxes.Count) boxes, $($joined[-1].Lines.Count) lines)"
$dir = $main

# 1b. The handles stay while the pointer crosses the gap out to one. From
# inside box 0, off its middle, the pointer goes up past its grip and then
# across to its top handle, and down its right edge, out past its resize
# handle, and then along to its right handle, in small steps. The handles
# must show at every step, and a press there starts a connection. Then a
# drag from that handle onto box 1's body goes on, off its middle, out to box
# 1's top handle, keeping box 1 as its target all the way, and the release
# there connects to box 1's top. In a copy of the seed, so the steps after
# this one see one connection.
$mainDir = $dir
$dir = Join-Path $Data 'hover'
& "$examples\seed.exe" $dir --canvas 3 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
function Walk([double]$x0, [double]$y0, [double]$x1, [double]$y1, [double]$step = 3) {
    $n = [Math]::Max(1, [Math]::Ceiling([Math]::Max([Math]::Abs($x1 - $x0), [Math]::Abs($y1 - $y0)) / $step))
    for ($k = 1; $k -le $n; $k++) { Move-To ($x0 + ($x1 - $x0) * $k / $n) ($y0 + ($y1 - $y0) * $k / $n) }
}
# Each handle state in order with the pointer it showed under. A snapshot
# whose handles didn't change shows the ones before it.
function Get-States($run) {
    $last = $null
    foreach ($s in $run) {
        $shown = if ($s.Handles.Count) { $s.Handles } elseif ($last) { @($last) } else { @() }
        foreach ($h in $shown) { $last = $h; [pscustomobject]@{ Pointer = $s.Pointer; Boxes = $h.Boxes; Target = $h.Target } }
    }
}
# Every handle state from the first that shows box 0 up to the press:
# whether each shows it, and whether the press started a connection.
function Test-Kept($run, [string]$what) {
    $seen = @(Get-States $run)
    $from = [Array]::FindIndex($seen, [Predicate[object]] { param($h) $h.Boxes -contains 0 })
    $to = [Array]::FindIndex($seen, [Predicate[object]] { param($h) $h.Pointer -eq 'connecting' })
    $states = if ($from -ge 0 -and $to -gt $from) { @($seen[$from..($to - 1)]) } else { @() }
    $hid = @($states | Where-Object { $_.Boxes -notcontains 0 })
    Check ($states.Count -ge 1 -and $hid.Count -eq 0) "$what, box 0's handles show at every step ($($states.Count) states, $($hid.Count) without them)"
    Check (@($run | Where-Object Pointer -eq 'connecting').Count -ge 1) "$what, a press on the handle starts a connection"
}
$topHandle = @($a.MidX, ($a.Top - 25))
$fromSide = $a.Left + [Math]::Min(30, ($a.Right - $a.Left) / 4)
$steps = @((Move-To $fromSide $a.MidY)) + @(Walk $fromSide $a.MidY $fromSide $topHandle[1]) + @(Walk $fromSide $topHandle[1] $topHandle[0] $topHandle[1])
$steps += @((Down $topHandle[0] $topHandle[1]), (Move-To ($a.Left - 60) $clear), (Up ($a.Left - 60) $clear), (Key 'escape'))
Test-Kept (Invoke-Flumen 'hover-top' $steps) 'out past the grip to the top handle'
$rightHandle = @(($a.Right + 17), $a.MidY)
$high = $a.Top + [Math]::Min(6, ($a.Bottom - $a.Top) / 4)
$steps = @((Move-To ($a.Right - 10) $high)) + @(Walk ($a.Right - 10) $high $rightHandle[0] $high 2) + @(Walk $rightHandle[0] $high $rightHandle[0] $rightHandle[1] 2)
$steps += @((Down $rightHandle[0] $rightHandle[1]), (Move-To ($a.Left - 60) $clear), (Up ($a.Left - 60) $clear), (Key 'escape'))
Test-Kept (Invoke-Flumen 'hover-right' $steps) 'out past the resize handle to the right handle'
$bTop = @($b.MidX, ($b.Top - 25))
$bSide = $b.Left + [Math]::Min(30, ($b.Right - $b.Left) / 4)
$steps = @((Move-To $a.MidX $a.MidY), (Move-To $rightHandle[0] $rightHandle[1]), (Down $rightHandle[0] $rightHandle[1]), (Move-To ($rightHandle[0] + 30) ($rightHandle[1] + 30)), (Move-To $bSide $b.MidY))
$steps += @(Walk $bSide $b.MidY $bSide $bTop[1]) + @(Walk $bSide $bTop[1] $bTop[0] $bTop[1]) + @((Up $bTop[0] $bTop[1]))
$run = Invoke-Flumen 'target-kept' $steps
$aimed = @(Get-States $run | Where-Object Pointer -eq 'connecting' | ForEach-Object Target)
$aimedAt = [Array]::IndexOf($aimed, @($aimed | Where-Object { $_ -like '1:*' })[0])
$lost = if ($aimedAt -ge 0) { @($aimed[$aimedAt..($aimed.Count - 1)] | Where-Object { $_ -notlike '1:*' }) } else { @('never') }
Check ($aimedAt -ge 0 -and $lost.Count -eq 0) "a drag onto box 1 keeps it as the target on the way out to its top handle ($($aimed -join ' '))"
$made = $run[-1].Lines
Check ($made.Count -eq 1 -and $made[0].From -eq 0 -and $made[0].To -eq 1 -and $made[0].ToSide -eq 'top') "the release on box 1's top handle connects to its top ($(@($made | ForEach-Object { "$($_.From):$($_.FromSide) to $($_.To):$($_.ToSide)" }) -join ', '))"
$dir = $mainDir

# 2. Move one box by its grip, resize the other by its edge, and type in the first.
# The card's padding above its text is its grip.
$grip = @($a.MidX, ($a.Top + 6))
$edge = @($b.Right, $b.MidY)
$steps = @(
    (Key 'escape'); (Move-To $grip[0] $grip[1]); (Down $grip[0] $grip[1]); (Move-To ($grip[0] + 20) ($grip[1] + 30)); (Up ($grip[0] + 30) ($grip[1] + 45))
    # A box shows its edge handles only once it is picked (M31e), so a click
    # picks the other box first.
    (Move-To $b.MidX $b.MidY); (Down $b.MidX $b.MidY); (Up $b.MidX $b.MidY)
    (Move-To $edge[0] $edge[1]); (Down $edge[0] $edge[1]); (Move-To ($edge[0] - 30) $edge[1]); (Up ($edge[0] - 60) $edge[1])
    (Down ($a.MidX + 30) ($a.MidY + 45)); (Up ($a.MidX + 30) ($a.MidY + 45)); @{ text = 'more words ' }; (Key 'escape')
)
$run = Invoke-Flumen 'reshape' $steps
$end = $run[-1]
$moved = $end.Boxes | Where-Object Seq -eq 0
Check ((Near $moved.X (($first.Boxes | Where-Object Seq -eq 0).X + 30)) -and (Near $moved.Y (($first.Boxes | Where-Object Seq -eq 0).Y + 45))) "the box moved by its grip ($($moved.X),$($moved.Y))"
Check (($end.Boxes | Where-Object Seq -eq 1).W -lt ($first.Boxes | Where-Object Seq -eq 1).W) 'the other box resized by its edge'
Test-Attached $end 'after moving, resizing, and typing'

# 3. Colour, arrowheads, label, and a border, from the keyboard.
$pick = @(1..4 | ForEach-Object { Key 'tab' })
$steps = $pick + @((Key 'c'), (Key 'a'), (Key 'enter'), @{ text = 'depends on' }, (Key 'enter'), (Key 'escape'), (Key 'tab'), (Key 'b'), (Key 'escape'))
$run = Invoke-Flumen 'settings' $steps
$end = $run[-1]
$c = $end.Lines[0]
Check ($c.Tint -eq 'red' -and $c.FromHead -eq 'arrow' -and $c.ToHead -eq 'none' -and $c.Label -eq 'depends on') "the connection's colour, arrowheads, and label changed ($($c.Tint), $($c.FromHead)/$($c.ToHead), '$($c.Label)')"
Check ($end.Borders -match '^\d+:text$') "the picked box took a border ($($end.Borders))"

# 4. Delete a connected box, and undo.
$run = Invoke-Flumen 'delete' @((Key 'tab'), (Key 'delete'), (Key 'ctrl-z'))
$gone = @($run | Where-Object { $_.Lines.Count -eq 0 })
$end = $run[-1]
Check ($gone.Count -ge 1) 'deleting a box removes its connection'
Check ($end.Lines.Count -eq 1 -and $end.Lines[0].Label -eq 'depends on' -and $end.Boxes.Count -eq 3) "one undo brings back the box and the connection ($($end.Boxes.Count) boxes, $($end.Lines.Count) connections)"
Test-Attached $end 'after undoing a delete'

# 5. Make, pick, and remove a connection with the keyboard alone.
$steps = @((Key 'tab'), (Key 'tab'), (Key 'tab'), (Key 'ctrl-l'), (Key 'enter'), (Key 'delete'), (Key 'ctrl-z'), (Key 'escape'))
$steps += @(1..5 | ForEach-Object { Key 'tab' })
$steps += @((Key 'delete'), (Key 'ctrl-z'), (Key 'escape'))
$run = Invoke-Flumen 'keyboard' $steps
$end = $run[-1]
Check (@($run | Where-Object Pointer -eq 'aiming').Count -ge 1) 'Ctrl+L aims a connection from the picked box'
Check (@($run | Where-Object { $_.Lines.Count -eq 2 -and $_.Line -eq "$(($_.Lines | ForEach-Object Seq | Measure-Object -Maximum).Maximum)" }).Count -ge 1) 'Enter makes it and picks it'
Check (@($run | Where-Object { $_.Lines.Count -eq 1 }).Count -ge 2) 'Delete removes it, by the pick it made and by Tab'
Check ($end.Lines.Count -eq 2) "undo brings it back each time ($($end.Lines.Count))"
Test-Attached $end 'after the keyboard steps'
$before = $end.Lines | ForEach-Object { "$($_.Seq) $($_.From):$($_.FromSide):$($_.FromHead) $($_.To):$($_.ToSide):$($_.ToHead) $($_.Tint) $($_.SX),$($_.SY) $($_.EX),$($_.EY) '$($_.Label)'" }

# 6. A restart finds the same connections.
$end = @(Invoke-Flumen 'restart' @())[-1]
$after = $end.Lines | ForEach-Object { "$($_.Seq) $($_.From):$($_.FromSide):$($_.FromHead) $($_.To):$($_.ToSide):$($_.ToHead) $($_.Tint) $($_.SX),$($_.SY) $($_.EX),$($_.EY) '$($_.Label)'" }
Check (($before -join '|') -eq ($after -join '|')) "a restart keeps every connection as it was ($($after.Count))"
Test-Attached $end 'after a restart'

# 7. The note space exports as a JSON Canvas file Obsidian can open.
$file = Join-Path $Data 'Board.canvas'
Invoke-Flumen 'export' @(@{ wait = 'tree-note' }, @{ click = 'row-more' }, @{ wait = 'row-menu-export' }, @{ export = $file }) | Out-Null
for ($i = 0; $i -lt 50 -and -not (Test-Path $file); $i++) { Start-Sleep -Milliseconds 100 }
Check (Test-Path $file) 'the export wrote a .canvas file'
if (Test-Path $file) {
    $canvas = Get-Content -Raw -Encoding utf8 $file | ConvertFrom-Json
    $ids = @($canvas.nodes | ForEach-Object { $_.id })
    Check ($canvas.nodes.Count -eq 3 -and $canvas.edges.Count -eq 2) "it holds three nodes and two edges ($($canvas.nodes.Count), $($canvas.edges.Count))"
    $joined = @($canvas.edges | Where-Object { $ids -contains $_.fromNode -and $ids -contains $_.toNode -and $_.fromSide -and $_.toSide -and $_.fromEnd -and $_.toEnd })
    Check ($joined.Count -eq 2) "each edge names its nodes, sides, and ends ($($joined.Count))"
    Check (@($canvas.edges | Where-Object { $_.label -eq 'depends on' -and $_.color -eq '1' }).Count -eq 1) 'the label and the colour are in the file'
}

if ($script:failures) { "check-connections failed: $($script:failures) of $($script:passes + $script:failures)"; exit 1 }
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
"check-connections passed: $($script:passes) checks"
