# Where the icon goes and stays: a drag remembered per monitor and opened
# there again, a drop kept where it was let go and moved only to stay
# inside the work area, a click and a press past the drag threshold on
# the disc, its size through a drag, two monitors at
# different scales, the progress ring of a running timer, a click after a
# drag, and a display change. The drags are the replay's drag-icon, which
# moves the window and then ends the drag as the user's move loop does.
# Captures of the icon go to $env:FLUMEN_FLOAT_SHOTS, or to a temp folder.

$displays = @([FlumenWin]::Monitors())
$primary = $displays | Where-Object Primary
function Scale([int]$logical, [int]$dpi) { [int][math]::Round($logical * $dpi / 96.0, [MidpointRounding]::AwayFromZero) }
function Logical([int]$physical, [int]$dpi) { [int][math]::Round($physical * 96.0 / $dpi, [MidpointRounding]::AwayFromZero) }
$side = Scale 40 $primary.Dpi
$defaultPlace = @(
    ($primary.Work[0] + $primary.Work[2] - (Scale 12 $primary.Dpi) - $side),
    ($primary.Work[1] + [int][math]::Floor(($primary.Work[3] - $side) / 2)), $side, $side)
# A new step each time: Save-Replay writes the step's time into it.
function WaitIcon { @{ wait = 'float-icon'; window = 'icon' } }
$shots = if ($env:FLUMEN_FLOAT_SHOTS) { $env:FLUMEN_FLOAT_SHOTS } else { Join-Path ([IO.Path]::GetTempPath()) 'flumen-float-shots' }
New-Item -ItemType Directory -Force $shots | Out-Null

function Get-Places([string]$dir) { @(Get-Dump $dir | Where-Object { $_ -like 'icon-place *' }) }
# The dump's line for the icon at $rect on $display.
function Place-Line($display, [int[]]$rect, [bool]$last) {
    $x = Logical ($rect[0] - $display.Bounds[0]) $display.Dpi
    $y = Logical ($rect[1] - $display.Bounds[1]) $display.Dpi
    "icon-place `"$($display.Device)`" $x,$y" + $(if ($last) { ' last' } else { '' })
}
# Runs a replay, and once step $at has run reads the icon window, and saves
# a capture of it when $Shot names a file. $IdleShot is a capture of the
# icon once step 0 has run, before the replay has changed anything.
function Watch-Icon([string]$dir, [string]$name, [object[]]$steps, [int]$at, [string]$Shot, [string]$IdleShot, [string[]]$Extra = @()) {
    $run = Start-Float $dir $name $steps $Extra
    if ($IdleShot -and (Wait-Step $run 0)) {
        Start-Sleep -Milliseconds 300
        $idle = @(Get-ToolWindows $run) | Select-Object -First 1
        if ($idle) { Save-WindowShot $idle.Handle $IdleShot }
    }
    $seen = Wait-Step $run $at
    $icon = @(Get-ToolWindows $run) | Select-Object -First 1
    $client = if ($icon) { [FlumenWin]::ClientRect($icon.Handle) } else { @(0, 0, 0, 0) }
    if ($Shot -and $icon) { Save-WindowShot $icon.Handle $Shot }
    $report = Complete-Float $run
    # The disc as the app reports it, which a running timer's pill is wider than.
    $disc = $report.Icons | Select-Object -Last 1
    [pscustomobject]@{ Seen = $seen; Icon = $icon; Client = $client; Report = $report; Disc = $disc }
}
# The clock offset a run printed as it quit, for the next run on its data.
function Offset-Of($report) { [string](@($report.Lines | Where-Object { $_ -like 'clock-offset=*' }) -join '' -replace 'clock-offset=', '') }
# How coloured a capture of the icon is on the mark's ring at each turn from
# the top, clockwise: how far apart red, green and blue are in what the ring
# adds to the glass, the most of any pixel in the 3 by 3 square there, 0 for
# a grey. The glass takes the colour of what is behind it, so its own is read
# beside the mark, 16.5 above the centre, and taken off first. The pill's
# mark is 28 logical px with its ring 13 from its centre, which is 20 px in
# from the window's left and top, on the disc and at the pill's end alike.
# Its arc runs through the logo's colours and its track is a grey.
function Ring-Colour([string]$path, [double[]]$turns, [int]$dpi) {
    $a = [Drawing.Bitmap]::new($path)
    try {
        $r = 13 * $dpi / 96.0
        $c = 20 * $dpi / 96.0
        $glass = $a.GetPixel([int][math]::Floor($c), [int][math]::Floor($c - 16.5 * $dpi / 96.0))
        foreach ($t in $turns) {
            $x = [int][math]::Floor($c + $r * [math]::Sin(2 * [math]::PI * $t))
            $y = [int][math]::Floor($c - $r * [math]::Cos(2 * [math]::PI * $t))
            $most = 0
            foreach ($dx in -1..1) {
                foreach ($dy in -1..1) {
                    $p = $a.GetPixel($x + $dx, $y + $dy)
                    $added = @(($p.R - $glass.R), ($p.G - $glass.G), ($p.B - $glass.B)) | Sort-Object
                    $d = $added[2] - $added[0]
                    if ($d -gt $most) { $most = [int]$d }
                }
            }
            $most
        }
    } finally { $a.Dispose() }
}
# Whether the ring capture shows an arc from the top to $part of a turn,
# clockwise: coloured at three turns inside it, the last just short of its
# end, and grey just past its end, halfway round the rest, and just before
# the top. The idle capture is grey where it is looked at, clear of the wave
# and the stem of its larger logo. The ring's radius is 13 px, so "just",
# 0.06 of a turn, is 5 px: an arc that much too short or too long fails, and
# so does one drawn the other way.
function Test-RingDrawn([string]$idlePath, [string]$ringPath, [double]$part, [int]$dpi) {
    $turns = @(($part * 0.25), ($part * 0.5), ($part - 0.06), ($part + 0.06), ($part + (1 - $part) * 0.5), 0.94)
    $inside = @(Ring-Colour $ringPath $turns[0..2] $dpi)
    $outside = @(Ring-Colour $ringPath $turns[3..5] $dpi)
    $idle = @(Ring-Colour $idlePath @(0, 0.35, 0.45, 0.85, 0.95) $dpi)
    [pscustomobject]@{
        Ok = @($inside | Where-Object { $_ -lt 45 }).Count -eq 0 -and @($outside + $idle | Where-Object { $_ -gt 20 }).Count -eq 0
        Text = "colour inside the arc $($inside -join ','), outside it $($outside -join ','), idle $($idle -join ',')"
    }
}
function Ring-Near($report, [double]$want) { $r = Last-Ring $report; $r -match '^\d' -and [double]$r -ge $want -and [double]$r -le $want + 0.004 }
function Show-Rect($icon) { if ($icon) { "$($icon.Rect -join ',') at dpi $($icon.Dpi) on $($icon.Monitor.Device)" } else { 'no icon window' } }
# The ring the icon drew last before the timer stopped.
function Last-Ring($report) {
    $rings = @($report.Lines | ForEach-Object { if ($_ -match '^float-face snapshot=\d+ where=icon state=running shown=\S+ ring=(\S+) ') { $Matches[1] } })
    if ($rings) { $rings[-1] } else { '-' }
}
function Clean($report) { $report.Exited -and $report.ExitCode -eq 0 -and -not $report.Stderr }
# Drags the icon by $by, then waits for it again after the drop settled.
function Drag-Steps([int[]]$by) { @((WaitIcon), @{ os = 'drag-icon'; by = $by }, @{ pause = 600 }, (WaitIcon), @{ pause = 300 }, @{ quit = $true }) }
# With a Pomodoro running and $by gone, so the capture shows the ring. The
# run stores a session that ends that far ahead, so the next run on the same
# data passes this one's clock offset to start after it.
function Shot-Steps([string]$by) { @((WaitIcon), @{ key = 'ctrl-3' }, @{ wait = 'focus-gear' }, @{ click = 'focus-start' }, @{ advance = $by }, @{ pause = 800 }, (WaitIcon), @{ pause = 1000 }, @{ click = 'focus-stop' }, @{ wait = 'focus-start' }, @{ quit = $true }) }

# Fresh data: the default place, and nothing stored.
$places = New-Data 'places'
$w = Watch-Icon $places 'fresh' @((WaitIcon), @{ pause = 600 }, @{ quit = $true }) 0
Check ($w.Seen -and $w.Icon -and ($w.Icon.Rect -join ',') -eq ($defaultPlace -join ',')) "fresh data opens the icon at the default place $($defaultPlace -join ',') ($(Show-Rect $w.Icon))"
Check ((Get-Places $places).Count -eq 0 -and (Clean $w.Report)) "fresh data's dump has no icon-place line ($((Get-Places $places) -join ' | '))"

# A drag is remembered, and a restart opens the icon exactly there.
$by = @(-300, -100)
$dragged = Settle-Rect @(($defaultPlace[0] + $by[0]), ($defaultPlace[1] + $by[1]), $side, $side) $primary.Work
$w = Watch-Icon $places 'drag' (Drag-Steps $by) 2
$want = Place-Line $primary $dragged $true
Check ($w.Seen -and ($w.Icon.Rect -join ',') -eq ($dragged -join ',') -and $dragged[0] -lt $defaultPlace[0] - 100) "drag-icon by $($by -join ',') leaves the disc where it was let go, $($dragged -join ','), not against an edge ($(Show-Rect $w.Icon))"
$got = @(Get-Places $places)
Check ($got.Count -eq 1 -and $got[0] -eq $want -and $w.Report.Events -contains 'drag-ended') "the drag wrote one place: $want ($($got -join ' | '))"
$w = Watch-Icon $places 'reopen' @((WaitIcon), @{ pause = 600 }, @{ quit = $true }) 0
Check ($w.Seen -and ($w.Icon.Rect -join ',') -eq ($dragged -join ',') -and (Clean $w.Report)) "a restart opens the icon at the dragged rect $($dragged -join ',') ($(Show-Rect $w.Icon))"
Check (((Get-Places $places) -join ' | ') -eq $want) "opening at the remembered place wrote nothing more"

# A drop partly outside the work area moves just inside it, and that place
# is the one stored.
$settle = New-Data 'settle'
$half = [int][math]::Floor($side / 2)
$inset = Scale 12 $primary.Dpi
$by = @(($half + $inset), ($primary.Work[1] + $primary.Work[3] - $defaultPlace[1] - $half))
$settled = @(($primary.Work[0] + $primary.Work[2] - $side), ($primary.Work[1] + $primary.Work[3] - $side), $side, $side)
$w = Watch-Icon $settle 'settle' (Drag-Steps $by) 2
Check ($w.Seen -and ($w.Icon.Rect -join ',') -eq ($settled -join ',') -and (Inside $w.Icon.Rect $primary.Work)) "a drop half past the work area's right and bottom edges is clamped just inside them, at $($settled -join ',') ($(Show-Rect $w.Icon))"
$want = Place-Line $primary $settled $true
Check (((Get-Places $settle) -join ' | ') -eq $want) "the stored place is the settled one: $want ($((Get-Places $settle) -join ' | '))"

# A click on the disc opens the bar, after the pointer rested on it long
# enough for the label to show, with the button held a moment as a hand
# holds it. The label never takes the click's place.
$press = New-Data 'press'
$steps = @((WaitIcon), @{ os = 'drag-icon'; by = @(-400, -150) }, @{ pause = 600 }, @{ hover = 'float-icon'; window = 'icon' }, @{ pause = 700 },
    @{ press = 'float-icon'; window = 'icon'; by = @(1, 1); ms = 300 }, @{ wait = 'float-field'; window = 'popup' }, @{ pause = 300 }, @{ quit = $true })
$report = Complete-Float (Start-Float $press 'press-click' $steps)
Check ((Clean $report) -and $report.Steps.Count -eq 6 -and $report.Events -contains 'icon-click' -and -not ($report.Events -contains 'drag-started') -and @($report.States.Popup) -contains 'capture') "a press and release on the disc, the label showing, opens the bar and starts no drag ($($report.Events -join ' '); $(@($report.States.Popup) -join ' -> '); $($report.Steps.Count) of 6 steps) $($report.Stderr)"

# A press that moves past the drag threshold drags and opens nothing, and
# the disc keeps its size and its shape through the press and the drag.
$dragging = New-Data 'press-drag'
$steps = @((WaitIcon), @{ os = 'drag-icon'; by = @(-400, -150) }, @{ pause = 600 }, @{ hover = 'float-icon'; window = 'icon' }, @{ pause = 700 },
    @{ press = 'float-icon'; window = 'icon'; by = @(-40, 0); ms = 900 }, @{ pause = 300 }, @{ os = 'drag-icon'; by = @(-200, 80) }, @{ pause = 600 }, (WaitIcon), @{ pause = 300 }, @{ quit = $true })
$run = Start-Float $dragging 'press-drag' $steps
# The hover step's line comes as it is sent; the press starts 820 ms later
# and holds 900 ms, so the second look is with the button down.
$null = Wait-Step $run 2
Start-Sleep -Milliseconds 500
$icon = @(Get-ToolWindows $run) | Select-Object -First 1
$before = if ($icon) { @($icon.Rect[2], $icon.Rect[3]) } else { @() }
$beforeShape = if ($icon) { [FloatRgn]::Box($icon.Handle) } else { $null }
Start-Sleep -Milliseconds 720
$held = @(Get-ToolWindows $run) | Select-Object -First 1
$heldShape = if ($held) { [FloatRgn]::Box($held.Handle) } else { $null }
$null = Wait-Step $run 5
Start-Sleep -Milliseconds 300
$after = @(Get-ToolWindows $run) | Select-Object -First 1
$afterShape = if ($after) { [FloatRgn]::Box($after.Handle) } else { $null }
$report = Complete-Float $run
$popups = @($report.States.Popup | Where-Object { $_ -ne 'closed' })
Check ((Clean $report) -and $report.Events -contains 'drag-started' -and -not ($report.Events -contains 'icon-click') -and $popups.Count -eq 0) "a press that moved 40 px started a drag and opened nothing ($($report.Events -join ' '))"
$sameHeld = $held -and $before.Count -eq 2 -and $held.Rect[2] -eq $before[0] -and $held.Rect[3] -eq $before[1] -and $heldShape -and $beforeShape -and (($heldShape -join ',') -eq ($beforeShape -join ','))
Check $sameHeld "while the button was down the disc kept its window, $($before -join ' by '), and its shape ($(if ($held) { $held.Rect[2..3] -join ' by ' }); shape $($beforeShape -join ',') then $($heldShape -join ','))"
$disc = $report.Icons | Select-Object -Last 1
Check ($after -and $after.Rect[3] -eq $side -and $afterShape -and $afterShape[3] -ge $side -and $afterShape[2] -ge $after.Rect[2] -and $disc -and $disc.Rect[2] -eq $side -and $disc.Rect[3] -eq $side) "after the drag the disc is $side px tall, its shape covers its whole window, and it is still $side by $side ($(if ($after) { $after.Rect -join ',' }); shape $($afterShape -join ','); disc $(if ($disc) { $disc.Rect -join ',' }))"

# The disc lights while the pointer is on it and dims once it leaves, here
# for the main window, which sends the disc no leave of its own. The light
# is all hover shows: the label that said what a click does is
# gone, so the window stays the disc's 40 px.
function Get-Lit($report) { @($report.Lines | ForEach-Object { if ($_ -match '^float-icon-lit lit=(true|false) unix-ms=(\d+)$') { [pscustomobject]@{ Lit = $Matches[1] -eq 'true'; At = [long]$Matches[2] } } }) }
function Get-Widths($report) { @($report.Lines | ForEach-Object { if ($_ -match '^float-icon-width width=(\d+) unix-ms=(\d+)$') { [pscustomobject]@{ W = [int]$Matches[1]; At = [long]$Matches[2] } } }) }
function Step-At($report, [int]$n) { @($report.Lines | ForEach-Object { if ($_ -match "^replay step=$n \S+ unix-ms=(\d+)$") { [long]$Matches[1] } })[0] }
$leave = New-Data 'label-leave'
$steps = @((WaitIcon), @{ os = 'drag-icon'; by = @(-400, -150) }, @{ pause = 600 }, @{ hover = 'float-icon'; window = 'icon' }, @{ pause = 700 },
    @{ hover = 'home-content' }, @{ pause = 700 }, @{ quit = $true })
$report = Complete-Float (Start-Float $leave 'label-leave' $steps)
$widths = Get-Widths $report
$lit = Get-Lit $report
$on = Step-At $report 2
$left = Step-At $report 3
$dimBefore = @($lit | Where-Object { $_.At -lt $on }) | Select-Object -Last 1
$litOn = @($lit | Where-Object { $_.Lit -and $_.At -ge $on -and $_.At -lt $left })
$last = $lit | Select-Object -Last 1
$shown = @($lit | ForEach-Object { "$(if ($_.Lit) { 'lit' } else { 'dim' }) +$($_.At - $on)" }) -join ' -> '
Check ((Clean $report) -and $on -and $left -and $dimBefore -and -not $dimBefore.Lit -and $litOn.Count -ge 1 -and $last -and -not $last.Lit -and $last.At -ge $left) "the disc was dim, lit while the pointer was on it, and dim again once it left ($shown ms from the hover; left at +$($left - $on))"
Check (@($widths | Where-Object { $_.W -ne 40 }).Count -eq 0) "hovering an idle disc showed no label: its window stayed 40 px wide ($(@($widths | ForEach-Object W) -join ' -> '))"

# A second click on the disc while the bar is open closes it as a click
# away does, keeping what was typed, though Windows tells the bar it lost
# the foreground before the disc hears its release; it does not open the
# bar again.
$second = New-Data 'second-click'
$steps = @((WaitIcon), @{ os = 'drag-icon'; by = @(-400, -150) }, @{ pause = 600 }, @{ click = 'float-icon'; window = 'icon' }, @{ wait = 'float-field'; window = 'popup' },
    @{ text = 'closed by the disc'; window = 'popup' }, @{ press = 'float-icon'; window = 'icon'; ms = 300; away = $true }, @{ gone = 'popup' }, @{ pause = 400 }, @{ quit = $true })
$report = Complete-Float (Start-Float $second 'second-click' $steps)
$kept = @($report.Lines | ForEach-Object { if ($_ -match '^float-capture outcome=saved text="(.*)" unix-ms=\d+$') { $Matches[1] } })
$popups = @($report.States.Popup)
$reopened = ($popups -join ' ') -match 'confirm.*capture'
# The bar heard it lost the foreground mid-press, and that was left to
# the click: no click away was handled.
$overridden = if ($report.Events -contains 'dismiss-away') { 0 } else { 1 }
$clicks = @($report.Events | Where-Object { $_ -eq 'icon-click' }).Count
Check ((Clean $report) -and $report.Steps.Count -eq 8 -and ($kept -join '|') -ceq 'closed by the disc' -and $clicks -eq 2 -and $overridden -eq 1 -and -not $reopened -and $popups[-1] -eq 'closed') "a second click on the disc closed the bar, saved what was typed once, showed the confirmation, and opened nothing again ($($kept -join '|'); $($popups -join ' -> '); $($report.Events -join ' '); $($report.Steps.Count) of 8 steps) $($report.Stderr)"

# No label shows as the bar closes by a click away, the pointer having
# gone from the disc to another window after it opened the bar.
$quiet = New-Data 'quiet-close'
$steps = @((WaitIcon), @{ os = 'drag-icon'; by = @(-400, -150) }, @{ pause = 600 }, @{ click = 'float-icon'; window = 'icon' }, @{ wait = 'float-field'; window = 'popup' },
    @{ text = 'away'; window = 'popup' }, @{ hover = 'home-content' }, @{ os = 'click-away' }, @{ gone = 'popup' }, @{ pause = 800 }, @{ quit = $true })
$report = Complete-Float (Start-Float $quiet 'quiet-close' $steps)
$away = Step-At $report 6
$flashed = @(Get-Widths $report | Where-Object { $_.W -gt 40 -and $_.At -ge $away })
Check ((Clean $report) -and $report.Steps.Count -eq 9 -and $flashed.Count -eq 0) "after a click away the bar closed with no label shown on the disc ($(@(Get-Widths $report | ForEach-Object W) -join ' -> '); $($report.Steps.Count) of 9 steps)"

# Two monitors: the place is kept per monitor, at each monitor's scale.
$other = @($displays | Where-Object { -not $_.Primary } | Sort-Object { $_.Dpi -eq $primary.Dpi }) | Select-Object -First 1
$what = 'the icon is remembered on a second monitor at its own scale'
if ($displays.Count -lt 2) {
    Skip-Check $what 'one monitor'
} else {
    $otherSide = Scale 40 $other.Dpi
    $target = Settle-Rect @(($other.Work[0] + 100), ($other.Work[1] + 100), $otherSide, $otherSide) $other.Work
    $by = @(($target[0] - $dragged[0]), ($target[1] - $dragged[1]))
    $w = Watch-Icon $places 'to-other' (Drag-Steps $by) 2
    Check ($w.Seen -and ($w.Icon.Rect -join ',') -eq ($target -join ',') -and $w.Icon.Dpi -eq $other.Dpi -and $w.Icon.Monitor.Device -eq $other.Device) "a drag onto $($other.Device) puts the icon at $($target -join ',') at dpi $($other.Dpi), $otherSide by $otherSide ($(Show-Rect $w.Icon))"
    $client = $w.Client
    Check ($client[2] -eq $otherSide -and $client[3] -eq $otherSide) "its client area is $otherSide by $otherSide physical px ($($client[2]) by $($client[3]))"
    $want = @((Place-Line $primary $dragged $false), (Place-Line $other $target $true)) | Sort-Object
    $got = @(Get-Places $places | Sort-Object)
    Check (($got -join ' | ') -eq ($want -join ' | ')) "the dump has a place on each monitor, the new one last: $($want -join ' | ') ($($got -join ' | '))"

    $idleOther = Join-Path $shots 'D3-icon-125-idle.png'; $ringOther = Join-Path $shots 'D3-icon-125.png'
    $w = Watch-Icon $places 'reopen-other' (Shot-Steps '10m') 5 $ringOther $idleOther
    Check ($w.Seen -and ($w.Disc.Rect -join ',') -eq ($target -join ',') -and $w.Icon.Dpi -eq $other.Dpi -and (Clean $w.Report)) "a restart opens the disc on $($other.Device) at $($target -join ',') at dpi $($other.Dpi), a pill while the timer runs ($(Show-Rect $w.Icon))"
    Check (Ring-Near $w.Report 0.4) "10 minutes into a 25-minute Pomodoro the ring is 0.400, give or take the seconds the run took (ring=$(Last-Ring $w.Report))"
    $drawn = Test-RingDrawn $idleOther $ringOther 0.4 $other.Dpi
    Check $drawn.Ok "the capture at $($other.Dpi) dpi shows that ring from the top to 0.4 of a turn and nothing past it ($($drawn.Text))"
    $offset = Offset-Of $w.Report

    $by = @(($dragged[0] - $target[0]), ($dragged[1] - $target[1]))
    $w = Watch-Icon $places 'back' (Drag-Steps $by) 2 -Extra @('--clock-offset', $offset)
    Check ($w.Seen -and ($w.Icon.Rect -join ',') -eq ($dragged -join ',') -and $w.Icon.Dpi -eq $primary.Dpi) "a drag back puts the icon at $($dragged -join ',') at dpi $($primary.Dpi) ($(Show-Rect $w.Icon))"
    $want = @((Place-Line $primary $dragged $true), (Place-Line $other $target $false)) | Sort-Object
    $got = @(Get-Places $places | Sort-Object)
    Check (($got -join ' | ') -eq ($want -join ' | ')) "the primary's place is the latest again: $($want -join ' | ') ($($got -join ' | '))"
    $idlePrimary = Join-Path $shots 'D3-icon-100-idle.png'; $ringPrimary = Join-Path $shots 'D3-icon-100.png'
    $w = Watch-Icon $places 'reopen-primary' (Shot-Steps '20m') 5 $ringPrimary $idlePrimary @('--clock-offset', (Offset-Of $w.Report))
    Check ($w.Seen -and ($w.Disc.Rect -join ',') -eq ($dragged -join ',') -and $w.Icon.Dpi -eq $primary.Dpi -and (Clean $w.Report)) "a restart opens the disc on the primary at its place there, $($dragged -join ',') ($(Show-Rect $w.Icon))"
    Check (Ring-Near $w.Report 0.8) "on the clock the run before left, 20 minutes in the ring is 0.800, give or take the seconds the run took (ring=$(Last-Ring $w.Report))"
    $drawn = Test-RingDrawn $idlePrimary $ringPrimary 0.8 $primary.Dpi
    Check $drawn.Ok "the capture at $($primary.Dpi) dpi shows that ring from the top to 0.8 of a turn and nothing past it ($($drawn.Text))"
    "captures of the icon with its ring at each scale: $ringPrimary, $ringOther, idle beside them"
}

# The ring follows the timer the Focus page shows, second for second.
$ring = New-Data 'ring'
$steps = @(
    (WaitIcon), @{ pause = 500 }, @{ key = 'ctrl-3' }, @{ wait = 'focus-gear' }, @{ pause = 300 },
    @{ click = 'focus-start' }, @{ advance = '5m' }, @{ pause = 500 },
    @{ click = 'focus-pause' }, @{ pause = 400 }, @{ advance = '1m' }, @{ pause = 500 },
    @{ click = 'focus-stop' }, @{ wait = 'focus-start' },
    @{ click = 'focus-mode'; nth = 1 }, @{ click = 'focus-start' }, @{ pause = 1300 },
    @{ click = 'focus-stop' }, @{ wait = 'focus-start' }, @{ pause = 500 }, @{ quit = $true })
$report = Complete-Float (Start-Float $ring 'ring' $steps) 40000
$at = @{}
foreach ($line in $report.Lines) { if ($line -match '^replay step=(\d+) \S+ unix-ms=(\d+)$') { $at[[int]$Matches[1]] = [long]$Matches[2] } }
$icon = @($report.Lines | ForEach-Object {
        if ($_ -match '^float-face snapshot=\d+ where=icon state=(\w+) shown=(\S+) ring=(\S+) clock=\d+ unix-ms=(\d+)$') {
            [pscustomobject]@{ State = $Matches[1]; Shown = $Matches[2]; Ring = $Matches[3]; Time = [long]$Matches[4] }
        } })
$page = @($report.Lines | ForEach-Object {
        if ($_ -match '^focus-face snapshot=\d+ state=(\w+) shown=(\d+):(\d+) unix-ms=(\d+)$') {
            [pscustomobject]@{ State = $Matches[1]; Seconds = [int]$Matches[2] * 60 + [int]$Matches[3]; Time = [long]$Matches[4] }
        } })
function Faces([int]$from, [int]$to) { @($icon | Where-Object { $_.Time -ge $at[$from] -and $_.Time -lt $at[$to] }) }
function Show-Faces($faces) { ($faces | ForEach-Object { "$($_.State) $($_.Shown) $($_.Ring)" }) -join ', ' }
Check ((Clean $report) -and $at.ContainsKey(12)) "the ring's replay ran its steps ($($at.Count)) $($report.Stderr)"
if ($at.ContainsKey(12)) {
    $idle = @($icon | Where-Object { $_.Time -lt $at[3] })
    Check ($idle.Count -ge 1 -and @($idle | Where-Object { $_.Ring -ne '-' -or $_.State -ne 'idle' }).Count -eq 0) "idle, the icon draws no ring ($(Show-Faces $idle))"
    $advanced = Faces 4 5 | Select-Object -First 1
    Check ($advanced -and $advanced.State -eq 'running' -and $advanced.Ring -eq '0.200') "5 minutes into a 25-minute Pomodoro the ring is 0.200 ($(Show-Faces @($advanced)))"
    $paused = Faces 5 7
    $rings = @($paused | ForEach-Object Ring | Select-Object -Unique)
    Check ($paused.Count -ge 1 -and @($paused | Where-Object State -ne 'paused').Count -eq 0 -and $rings.Count -eq 1 -and @(Faces 6 7 | Where-Object { $_.Ring -ne $rings[0] }).Count -eq 0) "paused, the ring stays where it was, through an advance of a minute ($(Show-Faces $paused))"
    $watch = Faces 10 11
    Check (@($watch | Where-Object { $_.State -eq 'running' -and $_.Ring -eq 'whole' }).Count -ge 1 -and @($watch | Where-Object { $_.State -eq 'running' -and $_.Ring -ne 'whole' }).Count -eq 0) "a running stopwatch draws the whole ring ($(Show-Faces $watch))"
    $last = $icon | Select-Object -Last 1
    Check ($last.State -eq 'idle' -and $last.Ring -eq '-' -and $last.Time -ge $at[11]) "stopped, the ring is gone ($(Show-Faces @($last)))"
    # The page shows the time left rounded up to a whole second, so the ring
    # can be up to one second of 1500 past what that time implies. The icon
    # draws again while its dot breathes, so a ring is checked against the
    # page as it was then, or as it drew within 100 ms after.
    $timed = @($icon | Where-Object { $_.Ring -match '^\d' -and $_.Time -ge $at[3] -and $_.Time -lt $at[7] })
    $off = foreach ($f in $timed) {
        $before = $page | Where-Object { $_.Time -le $f.Time -and $_.State -eq $f.State } | Select-Object -Last 1
        $after = $page | Where-Object { $_.Time -gt $f.Time -and $_.Time -le $f.Time + 100 -and $_.State -eq $f.State } | Select-Object -First 1
        $fits = @($before, $after) | Where-Object { $_ } | Where-Object {
            $implied = (1500 - $_.Seconds) / 1500
            [double]$f.Ring -ge $implied - 0.0005 -and [double]$f.Ring -le $implied + 1 / 1500 + 0.0005
        }
        if (-not $fits) { "$($f.Ring) vs $(@(@($before, $after) | Where-Object { $_ } | ForEach-Object { [math]::Round((1500 - $_.Seconds) / 1500, 4) }) -join ' or ')" }
    }
    Check ($timed.Count -ge 3 -and @($off).Count -eq 0) "each of the $($timed.Count) rings of the Pomodoro matches the time the Focus page showed then ($(@($off) -join ', '))"
}

# A click on the icon after a drag is still the click.
$click = New-Data 'click'
$run = Start-Float $click 'click' @((WaitIcon), @{ os = 'drag-icon'; by = @(-60, 0) }, @{ pause = 500 }, @{ click = 'float-icon'; window = 'icon' }, @{ pause = 500 }, @{ quit = $true })
$report = Complete-Float $run
$ignored = @($report.Lines | Where-Object { $_ -match '^float-ignored kind=icon-click why="(.*)" unix-ms=\d+$' -and $Matches[1] -ne 'the companion is off' })
$clicked = ($report.Events -contains 'icon-click') -or $ignored.Count -eq 1
Check ((Clean $report) -and $report.Events -contains 'drag-ended' -and $clicked) "after a drag a click on the icon reaches the controller as icon-click ($(if ($ignored) { $ignored[0] } else { $report.Events -join ' ' }))"

# A display change leaves a dragged icon where it is, shown or hidden, and
# writes nothing.
$moved = New-Data 'displays'
$by = @(-200, -50)
$placed = Settle-Rect @(($defaultPlace[0] + $by[0]), ($defaultPlace[1] + $by[1]), $side, $side) $primary.Work
$w = Watch-Icon $moved 'displays-drag' (Drag-Steps $by) 2
$before = (Get-Dump $moved) -join "`n"
$run = Start-Float $moved 'displays' @(
    (WaitIcon), @{ os = 'displays-changed' }, @{ pause = 600 }, (WaitIcon),
    @{ os = 'tray-click' }, @{ gone = 'icon' }, @{ os = 'displays-changed' }, @{ pause = 600 },
    @{ os = 'tray-click' }, (WaitIcon), @{ pause = 300 }, @{ quit = $true })
$shown = Wait-Step $run 2
$afterShown = @(Get-ToolWindows $run) | Select-Object -First 1
$back = Wait-Step $run 7
$afterHidden = @(Get-ToolWindows $run) | Select-Object -First 1
$report = Complete-Float $run
$after = (Get-Dump $moved) -join "`n"
Check ($w.Seen -and ($w.Icon.Rect -join ',') -eq ($placed -join ',') -and $shown -and ($afterShown.Rect -join ',') -eq ($placed -join ',')) "after a drag to $($placed -join ','), displays-changed leaves the icon there ($(Show-Rect $afterShown))"
Check ($back -and ($afterHidden.Rect -join ',') -eq ($placed -join ',') -and ($report.Events | Where-Object { $_ -eq 'displays-changed' }).Count -eq 2 -and (Clean $report) -and $report.Steps.Count -eq 9) "displays-changed is handled with the icon hidden too, and the icon shows again at its place ($(Show-Rect $afterHidden); $($report.Events -join ' '); $($report.Steps.Count) of 9 steps) $($report.Stderr)"
Check ($before -ceq $after -and @(Get-Places $moved).Count -eq 1) "displays-changed wrote nothing: the dump is the same, one place ($((Get-Places $moved) -join ' | '))"
