# Proves the floating companion in the running app. This file holds the
# helpers, and each file in scripts\float\ is one section of checks. The
# sections run in name order, and each one only adds checks.
#   pwsh -File scripts/check-float.ps1 [-TwoMonitors] [-Only <section name>]
#
# Unlike every other script, the launches here do not pass --no-companion.
# The run puts a small topmost icon on the screen, and hides and shows a
# real main window. It takes no foreground and sends no input through
# Windows: every launch passes --no-activate and is driven by --replay,
# under which the tray icon and the global hotkey are recorded, never
# registered. The launches with no replay are second processes on a data
# folder a replay already runs on, which wake the first or are refused, and exit.
#
# Launches pass --report-float and --report-focus. When the app quits it
# prints each state of the companion that differed from the one before
# (`float`), where the icon is (`float-icon`), and each event the controller
# handled (`float-event`). The checks read those, the dump, and the real
# windows through win.ps1. Stdout is read while the app runs, so a check can
# look at the windows, or start a second process, between two steps.
#
# A check that needs a second monitor prints NOT RUN on a PC with one.
# -TwoMonitors makes that a failure, for the run that has to prove both.
#
# Each run has its own data folder, named after the process, because two
# runs on one folder would be each other's second launch. A run that passes
# removes it.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) "flumen-check-float-$PID"),
    [switch]$TwoMonitors,
    [string]$Only
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$utf8 = [Text.UTF8Encoding]::new($false)
. (Join-Path $PSScriptRoot 'win.ps1')

$script:failures = 0
$script:passes = 0
$script:notRun = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}
# A check this PC cannot run. It never counts as a pass.
function Skip-Check([string]$what, [string]$why) {
    if ($TwoMonitors -and $why -like 'one monitor*') { Check $false "$what (not run: $why, and -TwoMonitors asked for it)"; return }
    "NOT RUN $what`: $why"; $script:notRun++
}

function New-Data([string]$name) {
    $dir = Join-Path $Data $name
    Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force $dir | Out-Null
    $dir
}
function Get-Dump([string]$dir) {
    $dump = & "$examples\dump.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    @($dump)
}

# Steps 120 ms apart. @{ pause = <ms> } adds to the gap before the next step.
# No quit is added: a replay here ends in quit, in the tray's Quit, or with
# the main window.
function Save-Replay([string]$dir, [string]$name, [object[]]$steps, [int]$gap = 120) {
    $t = 0
    $timed = foreach ($s in $steps) {
        if ($s.Contains('pause')) { $t += $s.pause; continue }
        $s.at = $t; $t += $gap; $s
    }
    $path = Join-Path $dir "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
    $path
}

# Starts the app on a replay and returns the run. Its lines arrive through
# Read-Until and Complete-Float.
function Start-Float([string]$dir, [string]$name, [object[]]$steps, [string[]]$Extra = @()) {
    $replay = Save-Replay $dir $name $steps
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in @('--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-float', '--report-focus') + $Extra) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    [pscustomobject]@{
        Process = $p; Id = [uint32]$p.Id; Lines = [Collections.Generic.List[string]]::new()
        Stderr = $p.StandardError.ReadToEndAsync(); Pending = $null; Ended = $false
    }
}

# Reads the run's stdout until a line matches, and returns that line, or
# $null when the output ended or the time ran out first.
function Read-Until($run, [string]$pattern, [int]$timeoutMs = 10000) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while (-not $run.Ended -and $sw.ElapsedMilliseconds -lt $timeoutMs) {
        if (-not $run.Pending) { $run.Pending = $run.Process.StandardOutput.ReadLineAsync() }
        if (-not $run.Pending.Wait(50)) { continue }
        $line = $run.Pending.Result
        $run.Pending = $null
        if ($null -eq $line) { $run.Ended = $true; break }
        $run.Lines.Add($line)
        if ($line -match $pattern) { return $line }
    }
    $null
}
# Waits until replay step n has run. False when the app ended first.
function Wait-Step($run, [int]$n) { [bool](Read-Until $run "^replay step=$n ") }

# Waits for the app to end by itself and returns what it printed, parsed.
# A run that does not end is killed, and says so.
function Complete-Float($run, [int]$timeoutMs = 20000) {
    $null = Read-Until $run '(?!)' $timeoutMs
    $exited = $run.Process.WaitForExit(3000)
    if (-not $exited) { Stop-Process -Id $run.Process.Id -Force; $run.Process.WaitForExit() }
    $report = Read-Float $run.Lines.ToArray()
    $report | Add-Member -NotePropertyMembers @{
        ExitCode = $run.Process.ExitCode; Exited = $exited; Stderr = $run.Stderr.Result.Trim()
    }
    $report
}

# The companion's report lines: each `float` snapshot, each place of the
# icon, and the name of each event the controller handled, in order.
function Read-Float([string[]]$lines) {
    $states = [Collections.Generic.List[object]]::new()
    $icons = [Collections.Generic.List[object]]::new()
    foreach ($line in $lines) {
        if ($line -match '^float snapshot=\d+ main=(\w+) icon=(\w+) popup=(\w+) tray=(\w+) hotkey=(\S+) hotkey-status=(\w+) unix-ms=\d+$') {
            $states.Add([pscustomobject]@{
                    Main = $Matches[1]; Icon = $Matches[2]; Popup = $Matches[3]; Tray = $Matches[4]; Hotkey = $Matches[5]; HotkeyStatus = $Matches[6]
                    Text = ($line -replace '^float snapshot=\d+ ' -replace ' unix-ms=\d+$')
                })
        } elseif ($line -match '^float-icon snapshot=\d+ monitor="((?:[^"\\]|\\.)*)" rect=(-?\d+),(-?\d+),(\d+),(\d+) dpi=(\d+) offset=(\d+),(\d+) unix-ms=\d+$') {
            $icons.Add([pscustomobject]@{
                    Monitor = ($Matches[1] -replace '\\\\', '\'); Rect = @([int]$Matches[2], [int]$Matches[3], [int]$Matches[4], [int]$Matches[5])
                    Dpi = [int]$Matches[6]; Offset = @([int]$Matches[7], [int]$Matches[8])
                })
        }
    }
    [pscustomobject]@{
        States = $states.ToArray()
        Icons = $icons.ToArray()
        Events = @($lines | ForEach-Object { if ($_ -match '^float-event kind=(\S+) unix-ms=\d+$') { $Matches[1] } })
        Steps = @($lines | Where-Object { $_ -like 'replay step=*' })
        Lines = $lines
    }
}
function Show-States($report) { ($report.States | ForEach-Object { "main=$($_.Main) icon=$($_.Icon)" }) -join ' -> ' }

# Where a dropped disc comes to rest, as the app computes it: where it was
# let go, moved only as far as it takes to be inside the work area.
function Settle-Rect([int[]]$r, [int[]]$work) {
    $x = [math]::Max([math]::Min($r[0], $work[0] + $work[2] - $r[2]), $work[0])
    $y = [math]::Max([math]::Min($r[1], $work[1] + $work[3] - $r[3]), $work[1])
    @($x, $y, $r[2], $r[3])
}

# A window's region as left, top, width, height in its own pixels, or
# nothing when it has none.
if (-not ('FloatRgn' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class FloatRgn {
    [StructLayout(LayoutKind.Sequential)] struct R { public int L, T, Rt, B; }
    [DllImport("gdi32.dll")] static extern IntPtr CreateRectRgn(int a, int b, int c, int d);
    [DllImport("user32.dll")] static extern int GetWindowRgn(IntPtr h, IntPtr r);
    [DllImport("gdi32.dll")] static extern int GetRgnBox(IntPtr r, out R b);
    [DllImport("gdi32.dll")] static extern bool DeleteObject(IntPtr o);
    public static int[] Box(IntPtr h) {
        IntPtr r = CreateRectRgn(0, 0, 0, 0);
        try {
            if (GetWindowRgn(h, r) < 2) return null;
            R b; GetRgnBox(r, out b);
            return new int[] { b.L, b.T, b.Rt - b.L, b.B - b.T };
        } finally { DeleteObject(r); }
    }
}
'@
}

# Each state of the companion's bar the run drew, and each save from it.
function Get-Bars($report) {
    @($report.Lines | ForEach-Object {
            if ($_ -match '^float-bar snapshot=\d+ view=(\w+) kind=(\w+) size=(\d+)x(\d+) hints=(\w+) menu=(\w+) dest="((?:[^"\\]|\\.)*)" chip="((?:[^"\\]|\\.)*)" shape=(-?\d+),(-?\d+),(\d+),(\d+) unix-ms=(\d+)$') {
                [pscustomobject]@{
                    View = $Matches[1]; Kind = $Matches[2]; W = [int]$Matches[3]; H = [int]$Matches[4]; Hints = $Matches[5] -eq 'true'
                    Menu = $Matches[6]; Dest = $Matches[7]; Chip = $Matches[8]
                    Shape = @([int]$Matches[9], [int]$Matches[10], [int]$Matches[11], [int]$Matches[12]); At = [long]$Matches[13]
                }
            } })
}
function Get-Saved($report) {
    @($report.Lines | ForEach-Object {
            if ($_ -match '^float-saved kind=(\w+) to=(\w+) name="((?:[^"\\]|\\.)*)" count=(\d+) unix-ms=\d+$') {
                [pscustomobject]@{ Kind = $Matches[1]; To = $Matches[2]; Name = $Matches[3]; Count = [int]$Matches[4]; Text = "$($Matches[1]) $($Matches[2]) $($Matches[3]) $($Matches[4])" }
            } })
}

$WS_POPUP = 0x80000000L; $WS_CAPTION = 0x00C00000L
$WS_EX_TOPMOST = 0x8L; $WS_EX_TOOLWINDOW = 0x80L; $WS_EX_NOACTIVATE = 0x08000000L
# One shown tool window of the process, as Windows describes it.
function Get-ToolWindow($h) {
    [pscustomobject]@{
        Handle = $h; Rect = [FlumenWin]::OuterRect($h); Dpi = [int][FlumenWin]::Dpi($h)
        Style = [long][FlumenWin]::Style($h) -band 0xFFFFFFFFL; ExStyle = [long][FlumenWin]::ExStyle($h) -band 0xFFFFFFFFL
        Monitor = [FlumenWin]::MonitorOf($h)
    }
}
function Get-ToolWindows($run) { @([FlumenWin]::ToolWindowsOf($run.Id) | ForEach-Object { Get-ToolWindow $_ }) }
function Get-MainWindows($run) { @([FlumenWin]::WindowsOf($run.Id)) }
function Inside([int[]]$inner, [int[]]$outer) {
    $inner[0] -ge $outer[0] -and $inner[1] -ge $outer[1] -and
    $inner[0] + $inner[2] -le $outer[0] + $outer[2] -and $inner[1] + $inner[3] -le $outer[1] + $outer[3]
}
# Whether a window of the process has the foreground.
function Test-OwnsForeground($run) {
    $fg = [FlumenWin]::GetForegroundWindow()
    @([FlumenWin]::WindowsOf($run.Id)) + @([FlumenWin]::ToolWindowsOf($run.Id)) -contains $fg
}

# The steps of a replay in the bar, for the sections that type in it.
function BarWaitIcon { @{ wait = 'float-icon'; window = 'icon' } }
function BarOpen { @{ click = 'float-icon'; window = 'icon' }; @{ wait = 'float-field'; window = 'popup' } }
function BarKey([string]$key) { @{ key = $key; window = 'popup' } }
function BarText([string]$text) { @{ text = $text; window = 'popup' } }
function BarClick([string]$probe, [int]$nth = 0) { @{ click = $probe; window = 'popup'; nth = $nth } }
function BarWait([string]$probe) { @{ wait = $probe; window = 'popup' } }
function BarGone { @{ gone = 'popup' } }
# A run that ended by itself, cleanly, after every step; pauses are no step.
function BarRan($report, [object[]]$steps) { $count = @($steps | Where-Object { -not $_.Contains('pause') }).Count; $report.Exited -and $report.ExitCode -eq 0 -and $report.Steps.Count -eq $count -and -not $report.Stderr }
function BarShow($report) { "exit $($report.ExitCode), $($report.Steps.Count) steps$(if ($report.Stderr) { ': ' + $report.Stderr })" }
function BarUnquote([string]$s) { $s -replace '\\n', "`n" -replace '\\"', '"' -replace '\\\\', '\' }
# Each note of the dump by name, with its blocks as "<kind> <text>".
function Read-Blocks([string[]]$dump) {
    $q = '"((?:[^"\\]|\\.)*)"'
    $notes = [ordered]@{}; $current = $null
    foreach ($line in $dump) {
        if ($line -match "^space $q") {
            $current = BarUnquote $Matches[1]
            $notes[$current] = [Collections.Generic.List[string]]::new()
        } elseif ($null -ne $current -and $line -match "^(\S+) \[[^\]]*\] $q") {
            if ($Matches[2]) { $notes[$current].Add("$($Matches[1]) $(BarUnquote $Matches[2])") }
        } elseif ($line -notmatch '^(box|view) ') {
            $current = $null
        }
    }
    $notes
}

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$sections = @(Get-ChildItem (Join-Path $PSScriptRoot 'float') -Filter '*.ps1' | Sort-Object Name | Where-Object { -not $Only -or $_.BaseName -like "*$Only*" })
if (-not $sections) { throw 'no section to run' }
try {
    foreach ($section in $sections) {
        "== $($section.BaseName)"
        . $section.FullName
    }
} finally {
    Get-Process flumen -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exePath -and $_.CommandLine -like "*$Data*" } | Stop-Process -Force
}

$summary = "$script:passes passed, $script:failures failed, $script:notRun not run"
if ($script:failures -gt 0) { "check-float failed: $summary (data kept in $Data)"; exit 1 }
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
"check-float passed: $summary"
