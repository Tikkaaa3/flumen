# Proves a screen reader hears each page's controls: reads the running
# app's UI Automation tree, as Narrator does, with System.Windows.Automation.
#   pwsh -File scripts/check-a11y.ps1 [-Data <dir>] [-Walk <name>] [-Dump]
# scripts/a11y/checks.psd1 lists the walks, each a launch on its own data
# folder, and their stops. A stop runs its keys through
# --replay, then holds while the check reads the tree. A stop passes when
# every line of Has names an element of the window, by control type, name,
# and states, no line of HasNot does, Focus names the element UIA reports as focused, and
# Description is the focused element's description. -Dump
# prints each stop's tree, to write a new stop from.
#
# At every stop, every element UIA can focus must have a name, so a new
# control without one fails on the pages the stops visit. A Quick stop reads
# only the element with the focus, for a walk's many small steps: where Tab
# goes in a menu, and where Escape leaves the keys. A walk with InView also
# fails at a stop whose focused control is outside the window, or taller
# than it and not in it at all. A walk with Companion
# starts the companion too, and its stops with Bar read the bar's window.
#
# AccessKit reports focus only while its window is active. The check never
# takes the foreground: it posts WM_ACTIVATE to the app's own window, the
# message Windows sends when it activates it, at launch and at each stop. The
# launch passes --no-activate, and --no-companion but for a Companion walk. Without -Walk the
# walks run two at a time, each by a copy of this script.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-a11y'),
    [string]$Walk,
    # The build is there: a copy of this script runs one walk of it.
    [switch]$Built,
    [switch]$Dump
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

if (-not $Built) {
    cargo build --release -q -p flumen -p flumen-store --bins --examples
    if ($LASTEXITCODE -ne 0) { throw 'build failed' }
}
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$utf8 = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = $utf8

Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
if (-not ('A11yWin' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class A11yWin {
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint msg, IntPtr w, IntPtr l);
    [DllImport("UIAutomationCore.dll")] public static extern int UiaGetPropertyValue(SafeHandle node, int id, [MarshalAs(UnmanagedType.Struct)] out object value);
}
'@
}
$WM_ACTIVATE = 0x0006
$WA_ACTIVE = 1

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}

$checks = Import-PowerShellDataFile (Join-Path $PSScriptRoot 'a11y\checks.psd1')

if (-not $Walk) {
    $names = @($checks.Walks.Name)
    $next = 0
    $running = @()
    $read = 0
    while ($next -lt $names.Count -or $running) {
        while ($next -lt $names.Count -and $running.Count -lt 2) {
            $name = $names[$next++]
            $psi = [Diagnostics.ProcessStartInfo]::new((Get-Process -Id $PID).Path)
            foreach ($a in @('-NoProfile', '-File', $PSCommandPath, '-Exe', $Exe, '-Data', (Join-Path $Data $name), '-Walk', $name, '-Built') + @(if ($Dump) { '-Dump' })) { $psi.ArgumentList.Add($a) }
            $psi.WorkingDirectory = (Get-Location).Path
            $psi.RedirectStandardOutput = $true
            $psi.RedirectStandardError = $true
            $psi.StandardOutputEncoding = $utf8
            $psi.UseShellExecute = $false
            $p = [Diagnostics.Process]::Start($psi)
            $running += [pscustomobject]@{ Name = $name; P = $p; Out = $p.StandardOutput.ReadToEndAsync(); Err = $p.StandardError.ReadToEndAsync() }
        }
        Start-Sleep -Milliseconds 100
        # Looked at once: a walk that ends in the meantime waits its turn.
        $ended = @($running | Where-Object { $_.P.HasExited })
        foreach ($r in $ended) {
            $lines = @($r.Out.Result -split "`r?`n" | Where-Object { $_ })
            "== $($r.Name)"
            $lines | Where-Object { $_ -notmatch '^(\d+) passed, (\d+) failed$' }
            if ($lines -and $lines[-1] -match '^(\d+) passed, (\d+) failed$') {
                $script:passes += [int]$Matches[1]
                $script:failures += [int]$Matches[2]
            }
            if (-not $lines -or $lines[-1] -notmatch ' failed$') { Check $false "walk $($r.Name) ran to the end: $($r.Err.Result.Trim())" }
        }
        $read += $ended.Count
        $running = @($running | Where-Object { $_ -notin $ended })
    }
    Check ($read -eq $names.Count) "every walk was read ($read of $($names.Count))"
    "$script:passes passed, $script:failures failed"
    if ($script:failures -gt 0) { exit 1 }
    exit 0
}
$checks = @{ Settle = $checks.Settle; Hold = $checks.Hold; Quick = $checks.Quick; Walk = @($checks.Walks | Where-Object { $_.Name -eq $Walk })[0] }
if (-not $checks.Walk) { throw "no walk named $Walk" }
# The due date menu opens on the month it is now.
$month = (Get-Date).ToString('MMMM', [Globalization.CultureInfo]::InvariantCulture)
foreach ($stop in $checks.Walk.Stops) {
    if ($stop.Has) { $stop.Has = @($stop.Has | ForEach-Object { $_.Replace('{month}', $month) }) }
}
# A stop with a Last is a round of a menu, a popover or a dialog: where the
# focus is as it opens, Shift+Tab from there to its last control and Tab on
# to its first, so neither leaves it, and where Escape gives the keys back.
$stops = @(foreach ($stop in $checks.Walk.Stops) {
        if (-not $stop.Last) { $stop; continue }
        @{ Name = "$($stop.Name), opened"; Keys = $stop.Keys; Focus = $stop.Focus; Quick = $true }
        @{ Name = "$($stop.Name), Shift+Tab to its last"; Keys = @('shift-tab'); Focus = $stop.Last; Quick = $true }
        @{ Name = "$($stop.Name), Tab round to its first"; Keys = @('tab'); Focus = $stop.First; Quick = $true }
        @{ Name = "$($stop.Name), Escape"; Keys = @('escape'); Focus = $stop.Back; Quick = $true }
    })

# A step is a key name, sent as a press and a release, tab*<n> and
# shift-tab*<n>, that many presses, type:<text>, press:<probe>[#n], a click
# on it by the replay's own pointer, wait:<probe>[#n], pause:<ms>, or
# answer:<file>, as in check-keyboard.ps1, or a replay step as a table.
function Get-Steps($token) {
    if ($token -is [hashtable]) { return , $token.Clone() }
    if ($token -match '^((?:shift-)?tab|up|down|enter)\*(\d+)$') { $key = $Matches[1]; return @(1..[int]$Matches[2] | ForEach-Object { Get-Steps $key }) }
    if ($token -like 'press:*') {
        $name, $nth = $token.Substring(6) -split '#'
        return , @{ click = $name; nth = [int]$(if ($nth) { $nth } else { 0 }) }
    }
    if ($token -like 'type:*') { return , @{ text = $token.Substring(5) } }
    if ($token -like 'wait:*') {
        $name, $nth = $token.Substring(5) -split '#'
        return , @{ wait = $name; nth = [int]$(if ($nth) { $nth } else { 0 }) }
    }
    if ($token -like 'pause:*') { return , @{ pause = [int]$token.Substring(6) } }
    if ($token -like 'answer:*') { return , @{ answer = (Join-Path $Data $token.Substring(7)) } }
    if ($token -notmatch '^[a-z0-9`,=/\\\-]+$') { throw "not a key: $token" }
    @(@{ key = $token; gap = 20 }, @{ release = $(if ($token -like "*--") { "-" } else { ($token -split "-")[-1] }) })
}

$Automation = [Windows.Automation.AutomationElement]

function Get-State($el) {
    $states = [Collections.Generic.List[string]]::new()
    $c = $el.Current
    if (-not $c.IsEnabled) { $states.Add('disabled') }
    $pattern = $null
    if ($el.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern, [ref]$pattern)) {
        $states.Add($(if ($pattern.Current.ToggleState -eq 'On') { 'on' } else { 'off' }))
    }
    if ($el.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern, [ref]$pattern)) {
        $states.Add($(if ($pattern.Current.IsSelected) { 'selected' } else { 'unselected' }))
    }
    if ($el.TryGetCurrentPattern([Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$pattern)) {
        $states.Add($(if ($pattern.Current.ExpandCollapseState -eq 'Expanded') { 'expanded' } else { 'collapsed' }))
    }
    if ($el.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref]$pattern)) {
        $states.Add("value=$($pattern.Current.Value)")
    }
    if ($c.HasKeyboardFocus) { $states.Add('focused') }
    $states
}

# AccessKit gives a description as UIA's FullDescription, which the
# managed client predates, so it is read from the element's own node.
$UIA_FullDescriptionPropertyId = 30159
$nodeOf = [Windows.Automation.AutomationElement].GetField('_hnode', [Reflection.BindingFlags]'NonPublic,Instance')
function Get-Description($el) {
    $value = $null
    $hr = [A11yWin]::UiaGetPropertyValue($nodeOf.GetValue($el), $UIA_FullDescriptionPropertyId, [ref]$value)
    if ($hr -eq 0 -and $value -is [string]) { $value }
}

function Read-Element($el) {
    try {
        $c = $el.Current
        [pscustomobject]@{
            Type      = $c.ControlType.ProgrammaticName -replace '^ControlType\.', ''
            Name      = $c.Name
            States    = @(Get-State $el)
            Focusable = $c.IsKeyboardFocusable
            Element   = $el
        }
    } catch [Windows.Automation.ElementNotAvailableException] { }
}

function Get-Tree($window) {
    $all = $window.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)
    foreach ($el in $all) { Read-Element $el }
}

function Format-Element($e) { "$($e.Type) `"$($e.Name)`"$(if ($e.States) { ' ' + ($e.States -join ' ') })" }

# 'Type "Name" state state' matches an element of that type and name that
# shows every state listed. value= comes last and takes the rest, spaces
# and all.
function Test-Element($tree, [string]$want) {
    if ($want -notmatch '^(\w+) "([^"]*)"((?: [a-z]+(?= |$))*)(?: (value=.*))?$') { throw "not an element: $want" }
    $type, $name = $Matches[1], $Matches[2]
    $states = @(@($Matches[3] -split ' ') + @($Matches[4]) | Where-Object { $_ })
    @($tree | Where-Object {
            $e = $_
            # A `*` in the name stands for any text, as a date the run makes.
            $named = if ($name.Contains('*')) { $e.Name -like $name } else { $e.Name -eq $name }
            $e.Type -eq $type -and $named -and -not @($states | Where-Object { $_ -notin $e.States })
        }).Count -gt 0
}

$dir = Join-Path $Data 'run'
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $dir | Out-Null
foreach ($seed in @($checks.Walk.Seed)) {
    $seeded = & "$examples\seed.exe" $dir @($seed -split ' ')
    if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
    "seed: $seeded"
}

if ($checks.Walk.Images) { & "$examples\seed.exe" $Data --image-files (Join-Path $Data 'images') | Out-Null }

# Every stop's keys, then a hold the check reads the tree in. A stop's last
# step is the release of its last key, or its last wait.
$steps = [Collections.Generic.List[object]]::new()
# A seed that leaves no note open starts on Home, as its walk says.
foreach ($s in @(Get-Steps "wait:$(if ($checks.Walk.Start) { $checks.Walk.Start } else { 'note-name' })")) { $steps.Add($s) }
$steps.Add(@{ pause = $checks.Settle })
$lastStep = @{}
foreach ($stop in $stops) {
    foreach ($token in $stop.Keys) { foreach ($s in Get-Steps $token) { $steps.Add($s) } }
    $lastStep[$stop.Name] = @($steps | Where-Object { -not $_.Contains('pause') }).Count - 1
    $steps.Add(@{ pause = $(if ($stop.Quick) { $checks.Quick } else { $checks.Hold }) })
}
$t = 0
$timed = foreach ($s in $steps) {
    if ($s.Contains('pause')) { $t += $s.pause; continue }
    $gap = if ($s.Contains('gap')) { $s.gap } else { 120 }
    $s.Remove('gap')
    $s.at = $t; $t += $gap; $s
}
$timed = @($timed) + @{ at = $t + 300; quit = $true }
$replay = Join-Path $Data 'a11y.json'
[IO.File]::WriteAllText($replay, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)

$psi = [Diagnostics.ProcessStartInfo]::new($exePath)
# The notes bar starts folded. These walks reach it from where
# it was open, so each launch starts as someone who left it open, keeping
# the saved tabs.
$barFile = Join-Path $dir 'tabs.json'
& { New-Item -ItemType Directory -Force $dir | Out-Null
    $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
    $saved['notes_bar'] = $true
    [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
foreach ($a in @($(if (-not $checks.Walk.Companion) { '--no-companion' }), '--data-dir', $dir, '--no-activate', '--replay', $replay) + @($checks.Walk.Args)) { if ($a) { $psi.ArgumentList.Add($a) } }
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
$stderr = $p.StandardError.ReadToEndAsync()
# A wedged app fails the check rather than hold the gates.
function Wait-Read($read, [int]$seconds, [string]$what) {
    if (-not $read.Wait([TimeSpan]::FromSeconds($seconds))) { throw "flumen $what for $seconds s" }
    $read.Result
}
try {
    $hwnd = [IntPtr]::Zero
    $deadline = [DateTime]::Now.AddSeconds(30)
    while ($hwnd -eq [IntPtr]::Zero -and [DateTime]::Now -lt $deadline -and -not $p.HasExited) {
        Start-Sleep -Milliseconds 100
        $p.Refresh()
        $hwnd = $p.MainWindowHandle
    }
    if ($hwnd -eq [IntPtr]::Zero) { throw 'the main window never opened' }
    $window = $Automation::FromHandle($hwnd)
    [void][A11yWin]::PostMessage($hwnd, $WM_ACTIVATE, [IntPtr]$WA_ACTIVE, [IntPtr]::Zero)

    # The companion's bar is a window of its own, which opens and closes.
    $ofApp = [Windows.Automation.PropertyCondition]::new($Automation::ProcessIdProperty, $p.Id)
    $barName = [Windows.Automation.PropertyCondition]::new($Automation::NameProperty, 'Flumen companion')
    function Get-Bar {
        foreach ($top in $Automation::RootElement.FindAll([Windows.Automation.TreeScope]::Children, $ofApp)) {
            if ($top.Current.NativeWindowHandle -ne [int]$hwnd -and $top.FindFirst([Windows.Automation.TreeScope]::Descendants, $barName)) { return $top }
        }
    }

    $keyed = [Windows.Automation.PropertyCondition]::new($Automation::HasKeyboardFocusProperty, $true)
    foreach ($stop in $stops) {
        $hold = if ($stop.Quick) { $checks.Quick } else { $checks.Hold }
        $want = $lastStep[$stop.Name]
        while ($true) {
            $line = Wait-Read $p.StandardOutput.ReadLineAsync() 30 "ran no step before stop $($stop.Name)"
            if ($null -eq $line) { throw "flumen quit before stop $($stop.Name): $(Wait-Read $stderr 10 'kept stderr open')" }
            if ($line -match '^replay step=(\d+) .*unix-ms=(\d+)' -and [int]$Matches[1] -ge $want) { $ran = [long]$Matches[2]; break }
        }
        # The step has run; its frame and the tree update follow it. The
        # hold counts from when it ran, which can be before this read.
        $holdEnds = $ran + $hold
        # Windows deactivates the app whenever someone uses another window,
        # and AccessKit then reports no focus, so each stop activates it again.
        [void][A11yWin]::PostMessage($hwnd, $WM_ACTIVATE, [IntPtr]$WA_ACTIVE, [IntPtr]::Zero)
        do {
            $tree = @(if ($stop.Quick) {
                    $el = $window.FindFirst([Windows.Automation.TreeScope]::Descendants, $keyed)
                    if ($el) { Read-Element $el }
                } elseif ($stop.Bar) { $bar = Get-Bar; if ($bar) { Get-Tree $bar } } else { Get-Tree $window })
            $focused = $tree | Where-Object { 'focused' -in $_.States } | Select-Object -First 1
            $missing = @(@($stop.Has) | Where-Object { $_ -and -not (Test-Element $tree $_) })
            $focusOk = -not $stop.Focus -or ($focused -and (Test-Element @($focused) $stop.Focus))
            $described = if ($stop.Description -and $focused) { Get-Description $focused.Element }
            $describedOk = -not $stop.Description -or $described -ceq $stop.Description
            $extra = @(@($stop.HasNot) | Where-Object { $_ -and (Test-Element $tree $_) })
            # A control scrolls into view in the frame after it takes the keys.
            $inView = -not $checks.Walk.InView -or -not $focused -or $(
                $at = $focused.Element.Current.BoundingRectangle; $in = $window.Current.BoundingRectangle
                $both = [Windows.Rect]::Intersect($at, $in)
                -not $both.IsEmpty -and ($both.Height -ge $at.Height - 2 -or $at.Height -gt $in.Height))
            if (-not $missing -and -not $extra -and $focusOk -and $describedOk -and $inView) { break }
            # Someone clicking another window takes the activation back.
            if (-not $focused) { [void][A11yWin]::PostMessage($hwnd, $WM_ACTIVATE, [IntPtr]$WA_ACTIVE, [IntPtr]::Zero) }
            Start-Sleep -Milliseconds 50
        } while ([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() -lt $holdEnds - $hold / 5)
        $late = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() - $holdEnds
        if ($late -gt 0) { Check $false "$($stop.Name): read the tree within the hold, not $late ms after it" }
        if ($Dump) { "--- $($stop.Name)"; foreach ($e in $tree) { "  $(Format-Element $e)" } }
        foreach ($e in @($stop.HasNot | Where-Object { $_ })) { Check ($e -notin $extra) "$($stop.Name): no $e" }
        foreach ($m in $missing) { Check $false "$($stop.Name): $m" }
        if (-not $missing -and -not $stop.Quick) { Check $true "$($stop.Name): $(@($stop.Has | Where-Object { $_ }).Count) elements" }
        if ($stop.Focus) {
            Check $focusOk "$($stop.Name): focus on $($stop.Focus)$(if (-not $focusOk) { ', not ' + $(if ($focused) { Format-Element $focused } else { 'any element' }) })"
        }
        if ($checks.Walk.InView -and $focused) {
            Check $inView "$($stop.Name): $(Format-Element $focused) is in view ($([int]$at.Top)..$([int]$at.Bottom) in $([int]$in.Top)..$([int]$in.Bottom))"
        }
        if ($stop.Description) {
            $instead = if (-not $describedOk) { ", not [$described]" }
            Check $describedOk "$($stop.Name): the focused element's description is [$($stop.Description)]$instead"
        }
        if ($stop.Quick) { continue }
        $unnamed = @($tree | Where-Object { $_.Focusable -and -not $_.Name })
        Check ($unnamed.Count -eq 0) "$($stop.Name): every focusable element has a name$(if ($unnamed) { ': ' + (($unnamed | ForEach-Object { Format-Element $_ }) -join ', ') })"
    }
    if (-not $p.WaitForExit(60000)) { throw 'flumen did not quit after the replay' }
    $null = Wait-Read $p.StandardOutput.ReadToEndAsync() 10 'kept stdout open after quitting'
    $err = (Wait-Read $stderr 10 'kept stderr open after quitting').Trim()
    Check ($p.ExitCode -eq 0 -and -not $err) "the replay ran to the end (exit $($p.ExitCode)) $err"
} finally {
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
}

"$script:passes passed, $script:failures failed"
if ($script:failures -gt 0) { exit 1 }
