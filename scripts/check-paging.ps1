# Proves the page breaks in the running app on the seeded 20-page document.
#   pwsh -File scripts/check-paging.ps1
# Run `cargo build --release` first. Input goes only to the Flumen window
# (see win.ps1). When another window holds the foreground, a step waits and
# retries; it never sends to that window.
#
# Every launch passes --report-pages. When the app quits it prints each
# settled placement that differed from the one before: the page starts,
# the zoom, the caret's page, the page the indicator shows, and the
# selection. A fresh launch prints one placement, with the caret at the
# document's start, and every key below moves the caret, so placement n
# follows key n. The checks read those placements, the dump, the clipboard,
# and PrintWindow captures.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-paging'),
    [string]$Out = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-paging-out')
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
. "$PSScriptRoot\win.ps1"

$exePath = (Resolve-Path $Exe).Path
$script:failures = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what" } else { "FAIL $what"; $script:failures++ }
}

# The dark palette, which every launch but the light one forces.
$Desk = 0x1f1f23; $Sheet = 0x28282d; $Accent = 0xff6b6b; $Background = 0x232327
# The sheet's 1 px frame, between the sheet and the desk.
$Frame = 0x313137

function Retry([scriptblock]$send) {
    for ($try = 1; ; $try++) {
        try { & $send; return }
        catch {
            if ($try -ge 30 -or "$_" -notlike 'not sent*') { throw }
            Start-Sleep -Seconds 2
        }
    }
}

# The pause lets each key paint before the next, so each gets a placement.
function Key($h, [string]$combo, [int]$times = 1) {
    for ($i = 0; $i -lt $times; $i++) { Retry { Send-Key $h $combo }; Start-Sleep -Milliseconds 120 }
}
function Write-Chars($h, [string]$text) {
    foreach ($ch in $text.ToCharArray()) { Retry { Send-Typed $h "$ch" 0 }; Start-Sleep -Milliseconds 60 }
}

function Read-Placement([string]$line) {
    if ($line -notmatch '^pages count=(\d+) zoom=([\d.]+) caret-page=(\d+) view-page=(\d+) anchor=(\d+):(\d+) head=(\d+):(\d+) starts=(.*)$') {
        throw "unreadable report line: $line"
    }
    $m = $Matches
    $starts = @($m[9] -split ' ' | ForEach-Object {
            $f = $_ -split ':'
            , @([int]$f[0], [int]$f[1])
        })
    [pscustomobject]@{
        Line = $line; Count = [int]$m[1]; Zoom = [double]$m[2]
        CaretPage = [int]$m[3]; ViewPage = [int]$m[4]
        Anchor = @([int]$m[5], [int]$m[6]); Head = @([int]$m[7], [int]$m[8])
        Breaks = $m[9]; Starts = $starts
    }
}

# Launches with --report-pages, runs $drive with the window handle, quits
# with Alt+F4, and returns the placements and the shapes after the first
# settled placement.
function Invoke-Flumen([string[]]$extra, [scriptblock]$drive) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in @('--no-companion', '--data-dir', $Data, '--report-pages') + $extra) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    # The report is larger than the pipe's buffer, so it is read while the
    # app runs, or the app would block on quit.
    $stdout = $p.StandardOutput.ReadToEndAsync()
    try {
        $h = Wait-Window -ProcessId $p.Id
        Start-Sleep -Milliseconds 1500
        $null = & $drive $h $p
        Retry { Send-Key $h 'Alt+F4' }
        if (-not $p.WaitForExit(10000)) { throw 'flumen did not quit after Alt+F4' }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    $lines = @($stdout.Result -split "`r?`n" | Where-Object { $_ })
    $placements = @($lines | Where-Object { $_ -like 'pages *' } | ForEach-Object { Read-Placement $_ })
    if ($placements.Count -eq 0) { throw 'the app printed no settled placement' }
    $shapes = @($lines | Where-Object { $_ -like 'shapes-after-settle=*' })
    [pscustomobject]@{ Placements = $placements; Shapes = [int]($shapes[0] -replace 'shapes-after-settle=', '') }
}

function Get-Dump {
    $dump = cargo run --release -q -p flumen-store --example dump -- $Data 2>$null
    if ($LASTEXITCODE -ne 0) { throw 'dump failed' }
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

function Test-Before($a, $b) { $a[0] -lt $b[0] -or ($a[0] -eq $b[0] -and $a[1] -lt $b[1]) }

# The text between two (block, byte offset) points, blocks joined by a line
# break, as Ctrl+C copies it.
function Get-Between($texts, $a, $b) {
    if (Test-Before $b $a) { $a, $b = $b, $a }
    $utf8 = [Text.Encoding]::UTF8
    $parts = for ($i = $a[0]; $i -le $b[0]; $i++) {
        $bytes = $utf8.GetBytes($texts[$i])
        $from = if ($i -eq $a[0]) { $a[1] } else { 0 }
        $to = if ($i -eq $b[0]) { $b[1] } else { $bytes.Length }
        $utf8.GetString($bytes, $from, $to - $from)
    }
    $parts -join "`n"
}

function Copy-Selection($h) {
    Set-Clipboard -Value 'nothing copied'
    Key $h 'Ctrl+C'
    Start-Sleep -Milliseconds 200
    (Get-Clipboard -Raw) -replace "`r`n", "`n"
}

# Where a copy differs from the dump's text, for a failed check.
function Show-Difference([string]$got, [string]$want) {
    if ($got -ceq $want) { return '' }
    $i = 0; while ($i -lt $got.Length -and $i -lt $want.Length -and $got[$i] -ceq $want[$i]) { $i++ }
    $show = { param($s) ($s.Substring($i, [Math]::Min(40, $s.Length - $i)) -replace "`n", '
') }
    "; copied $($got.Length) characters, first difference at $i`: got '$(& $show $got)', want '$(& $show $want)'"
}

function Read-Pixel($bmp, [int]$x, [int]$y) { $bmp.GetPixel($x, $y).ToArgb() -band 0xffffff }

# The left edge of the sheet in a capture, from the middle row.
function Find-SheetLeft($bmp) {
    $y = [int]($bmp.Height / 2)
    for ($x = 0; $x -lt $bmp.Width; $x++) { if ((Read-Pixel $bmp $x $y) -eq $Sheet) { return $x } }
    throw 'no sheet in the middle row'
}

# The caret is the only narrow accent mark taller than a checkbox: a column
# with at least 16 accent pixels in a run, and none 3 pixels to either side,
# which rules out the app mark's filled square in the title bar. Returns its
# x and top.
function Find-Caret([string]$shot) {
    $bmp = [Drawing.Bitmap]::new($shot)
    try {
        for ($y = 0; $y -lt $bmp.Height; $y += 8) {
            for ($x = 3; $x -lt $bmp.Width - 3; $x++) {
                if ((Read-Pixel $bmp $x $y) -ne $Accent) { continue }
                $top = $y; while ($top -gt 0 -and (Read-Pixel $bmp $x ($top - 1)) -eq $Accent) { $top-- }
                $bottom = $y; while ($bottom -lt $bmp.Height - 1 -and (Read-Pixel $bmp $x ($bottom + 1)) -eq $Accent) { $bottom++ }
                $mid = [int](($top + $bottom) / 2)
                $wide = (Read-Pixel $bmp ($x - 3) $mid) -eq $Accent -or (Read-Pixel $bmp ($x + 3) $mid) -eq $Accent
                if ($bottom - $top + 1 -ge 16 -and -not $wide) { return @($x, $top) }
            }
        }
    } finally { $bmp.Dispose() }
    throw "no caret in $shot"
}

# The desk between two sheets, from a column in the sheet's left margin.
function Find-Gap([string]$shot) {
    $bmp = [Drawing.Bitmap]::new($shot)
    try {
        $x = (Find-SheetLeft $bmp) + 10
        for ($y = 1; $y -lt $bmp.Height; $y++) {
            $above = Read-Pixel $bmp $x ($y - 1)
            $framed = $above -eq $Frame -and $y -ge 2 -and (Read-Pixel $bmp $x ($y - 2)) -eq $Sheet
            if ((Read-Pixel $bmp $x $y) -eq $Desk -and ($above -eq $Sheet -or $framed)) {
                for ($end = $y; $end -lt $bmp.Height; $end++) {
                    if ((Read-Pixel $bmp $x $end) -eq $Sheet) { return @($y, $end) }
                }
            }
        }
    } finally { $bmp.Dispose() }
    throw "no gap between sheets in $shot"
}

# The page indicator, small in the bottom-right corner since M19a took the
# status strip away: the corner right of the sheet, over the desk, so only
# the label changes there as the view scrolls. Then the sheet's left part
# above it, which moves.
function Find-Strip([string]$shot, [double]$scale) {
    $bmp = [Drawing.Bitmap]::new($shot)
    try {
        $left = Find-SheetLeft $bmp
        $bottom = $bmp.Height - 1
        $label = @([int]($bmp.Width - 90 * $scale), [int]($bottom - 26 * $scale), ($bmp.Width - 4), ($bottom - 1))
        $sheet = @(($left + 10), [int](48 * $scale), ($left + [int](300 * $scale)), ($label[1] - 1))
        return @($label, $sheet)
    } finally { $bmp.Dispose() }
}

function Measure-Difference([string]$a, [string]$b, $rect) {
    $x = [Drawing.Bitmap]::new($a); $y = [Drawing.Bitmap]::new($b)
    try {
        $diff = 0
        for ($j = $rect[1]; $j -le $rect[3]; $j++) {
            for ($i = $rect[0]; $i -le $rect[2]; $i++) {
                if ($x.GetPixel($i, $j).ToArgb() -ne $y.GetPixel($i, $j).ToArgb()) { $diff++ }
            }
        }
        return $diff
    } finally { $x.Dispose(); $y.Dispose() }
}

Remove-Item -Recurse -Force $Data, $Out -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data, $Out | Out-Null
cargo run --release -q -p flumen-store --example seed -- $Data --document 20
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
$seeded = Get-Dump
Check (@($seeded | Where-Object { $_ -like 'space *' }).Count -eq 1) 'the seed made one Pages Space'
$texts = @($seeded | Select-Object -Skip 1 | ForEach-Object { Read-Text $_ })
$userClipboard = Get-Clipboard -Raw

try {
    $downs = 60
    $learn = Invoke-Flumen @('--theme', 'dark') { param($h) Key $h 'Down' $downs }
    $first = $learn.Placements[0]
    "seeded document: $($first.Count) pages at zoom $($first.Zoom)"
    Check ($first.Head[0] -eq 0 -and $first.Head[1] -eq 0 -and $first.CaretPage -eq 1) 'a fresh launch puts the caret at the start, on page 1'
    Check ($learn.Placements.Count -eq $downs + 1) "each Down gave one placement ($($learn.Placements.Count - 1) of $downs)"
    $cross = 1..$downs | Where-Object { $learn.Placements[$_].CaretPage -eq 2 } | Select-Object -First 1
    if ($null -eq $cross) { throw "the caret never reached page 2 in $downs Downs" }
    $start2 = $first.Starts[1]
    $top2 = $learn.Placements[$cross].Head
    Check ($learn.Placements[$cross - 1].CaretPage -eq 1 -and $top2[0] -eq $start2[0] -and $top2[1] -ge $start2[1]) "Down $cross crossed the break onto page 2's first row (page 2 starts at $($start2 -join ':'), the caret is at $($top2 -join ':'))"

    $reopen = Invoke-Flumen @('--theme', 'dark') {
        param($h, $p)
        $outer = [FlumenWin]::OuterRect($h)
        Resize-Window $h $p.Id ($outer[2] - 300) $outer[3]
        Start-Sleep -Milliseconds 800
        Save-WindowShot $h "$Out\narrow.png"
        Resize-Window $h $p.Id $outer[2] $outer[3]
        Start-Sleep -Milliseconds 800
    }
    Check ($reopen.Placements[0].Line -eq $first.Line) 'a reopened document settles on the same placement'
    $zooms = @($reopen.Placements | ForEach-Object { $_.Zoom } | Select-Object -Unique)
    Check ($zooms.Count -ge 2) "the narrower window shrank the sheets (zooms $($zooms -join ', '))"
    Check (@($reopen.Placements | Where-Object { $_.Breaks -ne $first.Breaks }).Count -eq 0) 'resizing moved no break'
    Check ($reopen.Placements[-1].Line -eq $first.Line) 'the window back at its size shows the first placement'
    Check ($reopen.Shapes -eq 0) "resizing shaped no block ($($reopen.Shapes))"

    $light = Invoke-Flumen @('--theme', 'light') { }
    Check ($light.Placements[0].Line -eq $first.Line) 'the light theme settles on the same placement'

    $shots = @{}
    $moves = Invoke-Flumen @('--theme', 'dark') {
        param($h)
        Key $h 'Down' ($cross - 1)
        foreach ($k in 'Down', 'Up', 'Down', 'End', 'Home', 'Up', 'End', 'Right', 'Left', 'Left') { Key $h $k }
        Save-WindowShot $h "$Out\before-pagedown.png"
        Key $h 'PageDown'
        Save-WindowShot $h "$Out\after-pagedown.png"
        Key $h 'PageUp'
        Save-WindowShot $h "$Out\after-pageup.png"
    }
    $steps = @(
        @('Down onto the row at the top of page 2', 2),
        @('Up back to page 1', 1),
        @('Down again', 2),
        @('End on the row at the top of page 2', 2),
        @('Home on the row at the top of page 2', 2),
        @('Up to the last row of page 1', 1),
        @('End on the last row of page 1', 1),
        @('Right across the break', 2),
        @('Left back to the break', $(if ($start2[1] -gt 0) { 2 } else { 1 })),
        @('Left onto page 1', 1),
        @('PageDown from the last row of page 1', 2),
        @('PageUp back', 1)
    )
    $at = $cross - 1
    Check ($moves.Placements.Count -eq $at + $steps.Count + 1) "each key gave one placement ($($moves.Placements.Count - 1) of $($at + $steps.Count))"
    Check ($moves.Placements[$at].CaretPage -eq 1) "after $at Downs the caret is on page 1"
    for ($i = 0; $i -lt $steps.Count; $i++) {
        $got = $moves.Placements[$at + 1 + $i]
        Check ($got.CaretPage -eq $steps[$i][1]) "$($steps[$i][0]): caret on page $($got.CaretPage), expected $($steps[$i][1])"
    }
    $homeAt = $moves.Placements[$at + 5].Head
    Check ($homeAt[0] -eq $start2[0] -and $homeAt[1] -eq $start2[1]) "Home lands on page 2's first character ($($homeAt -join ':'))"
    $end1 = $moves.Placements[$at + 7].Head
    "End on page 1's last row is at $($end1 -join ':'), page 2 starts at $($start2 -join ':')"
    $before = Find-Caret "$Out\before-pagedown.png"
    $afterDown = Find-Caret "$Out\after-pagedown.png"
    $afterUp = Find-Caret "$Out\after-pageup.png"
    Check ([Math]::Abs($afterDown[1] - $before[1]) -le 1) "PageDown keeps the caret's place on screen (y $($before[1]) then $($afterDown[1]))"
    Check ([Math]::Abs($afterUp[1] - $afterDown[1]) -le 1) "PageUp keeps the caret's place on screen (y $($afterDown[1]) then $($afterUp[1]))"

    $script:copied = @{}
    $byDown = Invoke-Flumen @('--theme', 'dark') {
        param($h)
        Key $h 'Down' ($cross - 1)
        Key $h 'Shift+Down'
        $script:copied.down = Copy-Selection $h
    }
    $sel = $byDown.Placements[-1]
    Check ($sel.Anchor[0] -eq $learn.Placements[$cross - 1].Head[0] -and $sel.Anchor[1] -eq $learn.Placements[$cross - 1].Head[1] -and $sel.CaretPage -eq 2) "Shift+Down selects from page 1's last row onto page 2 ($($sel.Anchor -join ':') to $($sel.Head -join ':'))"
    $want = Get-Between $texts $sel.Anchor $sel.Head
    Check ($script:copied.down -ceq $want) "Ctrl+C copies the dump's text across the break ($($want.Length) characters$(Show-Difference $script:copied.down $want))"

    $byPage = Invoke-Flumen @('--theme', 'dark') {
        param($h)
        Key $h 'Down' ($cross - 1)
        Key $h 'Shift+PageDown'
        $script:copied.page = Copy-Selection $h
    }
    $sel = $byPage.Placements[-1]
    Check ($sel.CaretPage -eq 2 -and (Test-Before $sel.Anchor $start2) -and -not (Test-Before $sel.Head $start2)) "Shift+PageDown selects across the break ($($sel.Anchor -join ':') to $($sel.Head -join ':'))"
    $want = Get-Between $texts $sel.Anchor $sel.Head
    Check ($script:copied.page -ceq $want) "Ctrl+C copies the dump's text across the break ($($want.Length) characters$(Show-Difference $script:copied.page $want))"

    $byDrag = Invoke-Flumen @('--theme', 'dark') {
        param($h)
        Key $h 'Down' $cross
        Save-WindowShot $h "$Out\before-drag.png"
        $gap = Find-Gap "$Out\before-drag.png"
        $x = [int]([FlumenWin]::ClientRect($h)[2] * 0.6)
        $script:gap = $gap
        Retry { Drag-Client $h @($x, ($gap[0] - 90), $x, ($gap[0] - 30), $x, ($gap[1] + 30), $x, ($gap[1] + 90)) 20 }
        Start-Sleep -Milliseconds 200
        Save-WindowShot $h "$Out\after-drag.png"
        $script:copied.drag = Copy-Selection $h
    }
    $sel = $byDrag.Placements[-1]
    $page = $sel.CaretPage
    $startHere = $first.Starts[$page - 1]
    Check ($page -ge 2 -and (Test-Before $sel.Anchor $startHere) -and -not (Test-Before $sel.Head $startHere)) "a drag across the gap at y $($script:gap[0]) to $($script:gap[1]) selects across the break ($($sel.Anchor -join ':') to $($sel.Head -join ':'), page $page starts at $($startHere -join ':'))"
    $want = Get-Between $texts $sel.Anchor $sel.Head
    Check ($script:copied.drag -ceq $want) "Ctrl+C copies the dump's text across the break ($($want.Length) characters$(Show-Difference $script:copied.drag $want))"

    $script:scrolled = $null
    $wheel = Invoke-Flumen @('--theme', 'dark') {
        param($h)
        $scale = [FlumenWin]::Dpi($h) / 96.0
        Save-WindowShot $h "$Out\wheel-0.png"
        $strip, $sheets = Find-Strip "$Out\wheel-0.png" $scale
        $c = [FlumenWin]::ClientRect($h)
        for ($round = 1; $round -le 15; $round++) {
            Retry { Send-Wheel $h ([int]($c[2] * 0.6)) ([int]($c[3] * 0.5)) 3 }
            Start-Sleep -Milliseconds 300
            Save-WindowShot $h "$Out\wheel-$round.png"
            $label = Measure-Difference "$Out\wheel-0.png" "$Out\wheel-$round.png" $strip
            if ($label -gt 0) { break }
        }
        $script:scrolled = @($round, $label, (Measure-Difference "$Out\wheel-0.png" "$Out\wheel-$round.png" $sheets))
    }
    $round, $label, $moved = $script:scrolled
    Check ($moved -gt 0) "the wheel moved the view ($moved pixels changed over the sheets after $($round * 3) notches)"
    Check ($label -gt 0) "the page indicator changed ($label pixels in the corner)"
    $last = $wheel.Placements[-1]
    Check ($last.ViewPage -eq 2 -and $last.Head[0] -eq 0 -and $last.Head[1] -eq 0) "the indicator shows page 2 and the caret stayed at the start (view-page $($last.ViewPage), head $($last.Head -join ':'))"

    $words = ('lorem ipsum dolor sit amet ' * 8).Substring(0, 160)
    $find = Invoke-Flumen @('--theme', 'dark') {
        param($h)
        Write-Chars $h $words
        Key $h 'Backspace' $words.Length
    }
    $typed = @($find.Placements | Select-Object -Skip 1 | Where-Object { $_.Head[0] -eq 0 })
    $push = $typed | Where-Object { $_.Breaks -ne $first.Breaks } | Select-Object -First 1
    if ($null -eq $push) { throw "typing $($words.Length) characters moved no page start" }
    $pushed = $push.Head[1]
    $witness = 0..($first.Count - 1) | Where-Object { ($push.Starts[$_] -join ':') -ne ($first.Starts[$_] -join ':') } | Select-Object -First 1
    Check (Test-Before $push.Starts[$witness] $first.Starts[$witness]) "character $pushed pushed a row onto page $($witness + 1): it now starts at $($push.Starts[$witness] -join ':'), not $($first.Starts[$witness] -join ':')"
    Check ($find.Placements[-1].Line -eq $first.Line) 'deleting all 160 characters gave the first placement back'

    $pasted = $words.Substring(0, 100)
    $paste = Invoke-Flumen @('--theme', 'dark') {
        param($h)
        Set-Clipboard -Value $pasted
        Key $h 'Ctrl+V'
        Key $h 'Ctrl+Z'
    }
    Check ($paste.Placements.Count -eq 3) "the paste and its undo each gave one placement ($($paste.Placements.Count - 1) of 2)"
    $afterPaste = $paste.Placements[1]
    Check ($afterPaste.Head[1] -eq $pasted.Length -and (Test-Before $afterPaste.Starts[1] $first.Starts[1])) "pasting $($pasted.Length) characters at the start pushed a row onto page 2 (it starts at $($afterPaste.Starts[1] -join ':'))"
    Check ($paste.Placements[-1].Line -eq $first.Line) 'undoing the paste gave the first placement back'

    $pushPull = Invoke-Flumen @('--theme', 'dark') {
        param($h)
        Write-Chars $h $words.Substring(0, $pushed)
        Key $h 'Backspace' $pushed
    }
    $at = { param($n) $pushPull.Placements | Where-Object { $_.Head[0] -eq 0 -and $_.Head[1] -eq $n } | Select-Object -First 1 }
    Check ((& $at ($pushed - 1)).Breaks -eq $first.Breaks) "after $($pushed - 1) characters every page start is unchanged"
    Check (((& $at $pushed).Starts[$witness] -join ':') -eq ($push.Starts[$witness] -join ':')) "character $pushed moves page $($witness + 1)'s start again"
    Check ($pushPull.Placements[-1].Line -eq $first.Line) "$pushed Backspaces give the first placement back"
    $after = Get-Dump
    Check ((Compare-Object $after $seeded -SyncWindow 0).Count -eq 0) 'the dump is the seeded document again'
} finally {
    if ($userClipboard) { Set-Clipboard -Value $userClipboard }
}

"captures in $Out"
if ($script:failures -gt 0) { "check-paging failed: $script:failures"; exit 1 }
'check-paging passed'
