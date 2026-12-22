# Proves every page and every action the pointer can do is reachable from
# the keyboard, in the running app. scripts/keyboard/inventory.psd1 lists
# each action with the keys that do it and the report line it must leave,
# grouped in walks, one launch each. A walk's steps are keys, typed text,
# waits on probes, and pauses only, so no step can click.
#   pwsh -File scripts/check-keyboard.ps1 [-Walk <name>]
# It sends no input through Windows and never takes the foreground. Every
# launch passes --no-activate and --no-companion and drives the window
# with --replay and --report-focus.
#
# An action passes when a line matching its Expect appears in the report
# at or after the time its first step ran. A report line that carries no
# unix-ms belongs to the snapshot line above it. A snapshot line with no
# unix-ms of its own, such as the toolbar's, is printed with the others of
# its kind in the order they came, so it matches only an action that names
# After, by coming later than that line. An action whose effect no
# report line shows names a Dump instead, a regex a line of dump.exe's
# output, or a settings file's, must match once the walk has quit. One whose effect is a probe that
# paints ends its keys on a wait for it, which fails the walk if it never
# paints.
#
# Each launch also prints every probe that painted. A probe no action,
# Reached or Exceptions entry, or Shown name lists fails the check, so a
# new control on a page the walks visit can't go unlisted. Reached lists
# controls the keys get to whose press another script covers, Exceptions
# what stays pointer-only and why, and Shown probes no pointer acts on. An
# action whose Pointer never painted fails too, so the inventory can't go
# stale.
#
# A control's focus ring comes from keys::tab_stop, so the check also fails
# on a tab_index anywhere else in the app. A text field and the editor are
# tab stops through their own handles and show the keys with their caret.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-keyboard'),
    [string]$Walk,
    # The build is there: a copy of this script runs one walk of it.
    [switch]$Built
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

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}

$inventory = Import-PowerShellDataFile (Join-Path $PSScriptRoot 'keyboard\inventory.psd1')
$walks = @($inventory.Walks | Where-Object { -not $Walk -or $_.Name -eq $Walk })
if (-not $walks) { throw "no walk named $Walk" }

$painted = [Collections.Generic.HashSet[string]]::new()
$reachable = 0

# The whole inventory: each walk by a copy of this script, three at a time,
# since a walk is mostly waits.
if (-not $Walk) {
    Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force $Data | Out-Null
    $waiting = [Collections.Generic.Queue[string]]::new([string[]]$walks.Name)
    $running = @()
    $read = 0
    while ($waiting.Count -or $running) {
        while ($waiting.Count -and $running.Count -lt 3) {
            $name = $waiting.Dequeue()
            $psi = [Diagnostics.ProcessStartInfo]::new((Get-Process -Id $PID).Path)
            foreach ($a in '-NoProfile', '-File', $PSCommandPath, '-Exe', $Exe, '-Data', (Join-Path $Data $name), '-Walk', $name, '-Built') { $psi.ArgumentList.Add($a) }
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
            $whole = $lines -and $lines[-1] -match '^(\d+) passed, (\d+) failed$'
            if ($whole) { $script:passes += [int]$Matches[1]; $script:failures += [int]$Matches[2] }
            foreach ($line in $lines) {
                if ($line -match '^painted (\d+) (.*)$') {
                    $reachable += [int]$Matches[1]
                    foreach ($n in $Matches[2] -split ',') { if ($n) { [void]$painted.Add($n) } }
                } elseif ($line -notmatch '^\d+ passed, \d+ failed$') { $line }
            }
            if (-not $whole) { Check $false "walk $($r.Name) ran to the end: $($r.Err.Result.Trim())" }
        }
        $read += $ended.Count
        $running = @($running | Where-Object { $_ -notin $ended })
    }
    Check ($read -eq $walks.Count) "every walk was read ($read of $($walks.Count))"
    $walks = @()
}

$stray = @(Get-ChildItem crates/flumen/src -Recurse -Filter *.rs | Where-Object { $_.Name -ne 'keys.rs' } |
        Select-String -Pattern '\.tab_index\(')
if (-not $Walk) { Check ($stray.Count -eq 0) "every tab stop gets its ring from keys::tab_stop$(if ($stray) { ': ' + (($stray | ForEach-Object { "$($_.Filename):$($_.LineNumber)" }) -join ', ') })" }

# A step is a key name, sent as a press and a release, tab*<n> or another
# walking key so many times, or one of type:<text>, wait:<probe>[#n], pause:<ms>, advance:<length>, which moves
# the app's clock on and sends no input, or paste-image:<file>, Ctrl+V with
# one of seed.exe's image files on the clipboard, which the replay hands the
# editor without touching the real clipboard, or answer:<file>, which answers
# the next save or open picker with that file and presses nothing, or window:away,
# which has the window come to the front and go behind another one. A table
# is a replay step as it is.
function Get-Steps($token) {
    if ($token -is [hashtable]) { return , $token.Clone() }
    if ($token -match '^((?:shift-)?tab|up|down|left|right|enter)\*(\d+)$') { $key = $Matches[1]; return @(1..[int]$Matches[2] | ForEach-Object { Get-Steps $key }) }
    if ($token -like 'type:*') { return , @{ text = $token.Substring(5) } }
    if ($token -like 'wait:*') {
        $name, $nth = $token.Substring(5) -split '#'
        return , @{ wait = $name; nth = [int]$(if ($nth) { $nth } else { 0 }) }
    }
    if ($token -like 'pause:*') { return , @{ pause = [int]$token.Substring(6) } }
    if ($token -like 'advance:*') { return , @{ advance = $token.Substring(8) } }
    if ($token -like 'answer:*') { return , @{ answer = (Join-Path $Data $token.Substring(7)) } }
    if ($token -eq 'window:away') { return @(@{ active = $true }, @{ active = $false }) }
    if ($token -like 'paste-image:*') { return , @{ paste = @{ image = (Join-Path $images $token.Substring(12)) } } }
    if ($token -notmatch '^[a-z0-9`,=/\\\-]+$') { throw "not a key: $token" }
    @(@{ key = $token; gap = 20 }, @{ release = $(if ($token -like "*--") { "-" } else { ($token -split "-")[-1] }) })
}

function Save-Replay([string]$path, [object[]]$steps) {
    $t = 0
    $timed = foreach ($s in $steps) {
        if ($s.Contains('pause')) { $t += $s.pause; continue }
        $gap = if ($s.Contains('gap')) { $s.gap } else { 120 }
        $s.Remove('gap')
        $s.at = $t; $t += $gap; $s
    }
    $timed = @($timed) + @{ at = $t + 300; quit = $true }
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
}

function Invoke-Flumen([string]$dir, [string]$replay, [string[]]$Extra) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    # The notes bar starts folded. These walks reach it from where
    # it was open, so each launch starts as someone who left it open, keeping
    # the saved tabs.
    $barFile = Join-Path $dir 'tabs.json'
    & { New-Item -ItemType Directory -Force $dir | Out-Null
        $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
        $saved['notes_bar'] = $true
        [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-focus') + $Extra) { if ($a) { $psi.ArgumentList.Add($a) } }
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
    [pscustomobject]@{ Code = $p.ExitCode; Err = $stderr.Result.Trim(); Lines = @($stdout.Result -split "`r?`n" | Where-Object { $_ }) }
}

if ($Walk) { Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue }
New-Item -ItemType Directory -Force $Data | Out-Null
$images = Join-Path $Data 'images'
& "$examples\seed.exe" $Data --image-files $images | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'writing the image files failed' }

$today = [DateTime]::Now.Date
$days = @{
    today    = $today
    tomorrow = $today.AddDays(1)
    monday   = $today.AddDays((1..7 | Where-Object { $today.AddDays($_).DayOfWeek -eq 'Monday' } | Select-Object -First 1))
}
function Expand-Days([string]$pattern) {
    foreach ($k in $days.Keys) { $pattern = $pattern.Replace("{$k}", $days[$k].ToString('yyyy-MM-dd')) }
    $pattern
}

# {cx+n} and {cy+n} in an Expect, After, or Dump stand for the canvas view's
# centre, plus n, in canvas units: the view's corner plus half its size, as
# the walk's first canvas snapshot measured them. The size is the laid-out
# one, on device pixels, so 742 by 635 at 100% and 742.4 by 635.2 at 125%.
# A placeholder matches a number within 0.005 of its value, the report's
# two decimals, which also holds for the dump's f32s.
$placeholder = '\{(cx|cy)([+-]\d+(?:\.\d+)?)?\}'
function Get-ViewCentre([string[]]$lines) {
    foreach ($line in $lines) {
        if ($line -match '^canvas snapshot=\d+ view=(-?[\d.]+),(-?[\d.]+) zoom=\S+ size=([\d.]+),([\d.]+) ') {
            return [pscustomobject]@{ X = [double]$Matches[1] + [double]$Matches[3] / 2; Y = [double]$Matches[2] + [double]$Matches[4] / 2 }
        }
    }
    $null
}
function Get-Offset($m) { if ($m.Groups[2].Success) { [double]::Parse($m.Groups[2].Value, [Globalization.CultureInfo]::InvariantCulture) } else { 0 } }
function Show-Pattern([string]$pattern, $centre) {
    if ($null -eq $centre) { return $pattern }
    [regex]::Replace($pattern, $placeholder, {
            param($m)
            $base = if ($m.Groups[1].Value -eq 'cx') { $centre.X } else { $centre.Y }
            ($base + (Get-Offset $m)).ToString('0.00', [Globalization.CultureInfo]::InvariantCulture)
        })
}
function Test-Line([string]$line, [string]$pattern, $centre) {
    if ($pattern -notmatch $placeholder) { return $line -match $pattern }
    if ($null -eq $centre) { return $false }
    $want = [Collections.Generic.List[double]]::new()
    $regex = [regex]::Replace($pattern, $placeholder, {
            param($m)
            $base = if ($m.Groups[1].Value -eq 'cx') { $centre.X } else { $centre.Y }
            $want.Add($base + (Get-Offset $m))
            "(?<at$($want.Count - 1)>-?\d+(?:\.\d+)?)"
        })
    $m = [regex]::Match($line, $regex)
    if (-not $m.Success) { return $false }
    for ($i = 0; $i -lt $want.Count; $i++) {
        if ([math]::Abs([double]$m.Groups["at$i"].Value - $want[$i]) -ge 0.005) { return $false }
    }
    $true
}

foreach ($w in $walks) {
    $dir = Join-Path $Data $w.Name
    New-Item -ItemType Directory -Force $dir | Out-Null
    if ($w.Seed) {
        $seeded = & "$examples\seed.exe" $dir @($w.Seed)
        if ($LASTEXITCODE -ne 0) { throw "seeding $($w.Name) failed" }
        "seed $($w.Name): $seeded"
    }
    $steps = [Collections.Generic.List[object]]::new()
    foreach ($a in $w.Actions) {
        foreach ($token in $a.Keys) { foreach ($s in Get-Steps $token) { $steps.Add($s) } }
    }
    $replay = Join-Path $Data "$($w.Name).json"
    Save-Replay $replay $steps.ToArray()
    $run = Invoke-Flumen $dir $replay @($w.Args)
    [IO.File]::WriteAllLines((Join-Path $Data "$($w.Name).out"), [string[]]$run.Lines, $utf8)
    if ($run.Code -ne 0 -or $run.Err) {
        Check $false "walk $($w.Name) ran to the end (exit $($run.Code)): $($run.Err)"
        continue
    }
    $stepAt = @{}
    foreach ($line in $run.Lines) {
        if ($line -match '^replay step=(\d+) \S+ unix-ms=(\d+)$') { $stepAt[[int]$Matches[1]] = [long]$Matches[2] }
        if ($line -match '^probes-painted names=(.*)$') { foreach ($n in $Matches[1] -split ',') { if ($n) { [void]$painted.Add($n) } } }
    }
    # Each report line with the time of the snapshot it belongs to.
    $timed = [Collections.Generic.List[object]]::new()
    $at = 0
    foreach ($line in $run.Lines) {
        # A line a step printed, such as a palette command's or a copy's,
        # comes after that step's own line, and takes its time.
        if ($line -match '^replay step=\d+ \S+ unix-ms=(\d+)$') { $at = [long]$Matches[1]; continue }
        if ($line -like 'probes-painted *') { continue }
        if ($line -match ' unix-ms=(\d+)') { $at = [long]$Matches[1] } elseif ($line -match '^\S+ snapshot=') { $at = $null }
        $timed.Add([pscustomobject]@{ At = $at; Line = $line; Ix = $timed.Count })
    }
    # A step's own line comes once it has run, and the report's line for a
    # frame it caused can carry a time a moment before that.
    $replayIx = 0
    $wireIx = @{}
    foreach ($a in $w.Actions) {
        $wireIx[$a.Action] = $replayIx
        foreach ($token in $a.Keys) { $replayIx += @(Get-Steps $token | Where-Object { -not $_.Contains('pause') }).Count }
    }
    $dump = if (@($w.Actions | Where-Object { $_.Dump })) {
        # Its settings are the files beside the notes.
        @(& "$examples\dump.exe" $dir 2>$null) + @('appearance', 'drawing', 'mcp', 'tabs' | ForEach-Object { "$dir\$_.json" } | Where-Object { Test-Path $_ } |
                ForEach-Object { "$(Split-Path $_ -Leaf) $([IO.File]::ReadAllText($_) -replace '\s+', ' ')" })
    } else { @() }
    $centre = Get-ViewCentre $run.Lines
    foreach ($a in $w.Actions) {
        if (-not $a.Expect -and -not $a.Dump -and @($a.Keys)[-1] -notlike 'wait:*') { throw "$($a.Action) has no Expect or Dump and does not end on a wait" }
        $ran = $stepAt[$wireIx[$a.Action]]
        if ($null -eq $ran) {
            Check $false "$($a.Page): $($a.Action) ran its first step"
            continue
        }
        $from = $ran - 1
        # Plain patterns match inline; a function call a line is slow.
        $afterIx = if ($a.After -match $placeholder) { @($timed | Where-Object { Test-Line $_.Line $a.After $centre })[0].Ix }
        elseif ($a.After) { @($timed | Where-Object { $_.Line -match $a.After })[0].Ix } else { $null }
        $expect = Expand-Days $a.Expect
        $measured = $expect -match $placeholder
        $hit = if ($a.Expect) {
            @($timed | Where-Object {
                    $(if ($measured) { Test-Line $_.Line $expect $centre } else { $_.Line -match $expect }) -and $(if ($a.After) { $null -ne $afterIx -and $_.Ix -gt $afterIx -and ($null -eq $_.At -or $_.At -ge $from) } else { $null -ne $_.At -and $_.At -ge $from })
                })
        } else { @($true) }
        if ($a.Dump -and -not @($dump | Where-Object { Test-Line $_ $a.Dump $centre })) { $hit = @() }
        Check ($hit.Count -gt 0) "$($a.Page): $($a.Action) by $(($a.Keys | Where-Object { $_ -is [string] -and $_ -notlike 'wait:*' -and $_ -notlike 'pause:*' -and $_ -notlike 'answer:*' }) -join ' ')"
        if (-not $hit) { "  wanted /$(Show-Pattern $expect $centre)/ after $from$(if ($a.After) { " and after /$(Show-Pattern $a.After $centre)/" })$(if ($a.Dump) { " and /$(Show-Pattern $a.Dump $centre)/ in the dump" })$(if ($centre) { " (view centre $($centre.X),$($centre.Y))" })" }
        $reachable++
    }
}

if ($Walk) { "painted $reachable $($painted -join ',')" }
else {
    $named = [Collections.Generic.HashSet[string]]::new()
    foreach ($w in $inventory.Walks) { foreach ($a in $w.Actions) { foreach ($p in @($a.Pointer)) { if ($p) { [void]$named.Add($p) } } } }
    $excepted = [Collections.Generic.HashSet[string]]::new()
    foreach ($e in @($inventory.Exceptions) + @($inventory.Reached)) { foreach ($p in @($e.Pointer)) { if ($p) { [void]$excepted.Add($p) } } }
    $unlisted = @($painted | Where-Object { -not $named.Contains($_) -and -not $excepted.Contains($_) -and $_ -notin $inventory.Shown } | Sort-Object)
    Check ($unlisted.Count -eq 0) "every probe the walks painted is in the inventory$(if ($unlisted) { ': missing ' + ($unlisted -join ', ') })"
    $stale = @($named | Where-Object { -not $painted.Contains($_) } | Sort-Object)
    Check ($stale.Count -eq 0) "every action's pointer target painted in a walk$(if ($stale) { ': never painted ' + ($stale -join ', ') })"
    "inventory: $reachable actions reachable by keys and checked, $(@($inventory.Reached).Count) reached but not pressed, $(@($inventory.Exceptions).Count) pointer-only exceptions"
    foreach ($e in $inventory.Reached) { "  reached, not pressed: $($e.Page): $($e.Action). $($e.Reason)" }
    foreach ($e in $inventory.Exceptions) { "  pointer-only: $($e.Page): $($e.Action). $($e.Reason)" }
}

"$script:passes passed, $script:failures failed"
if ($script:failures -gt 0) { exit 1 }
