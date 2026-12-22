# Proves .ics calendars in the running app. A local server on 127.0.0.1
# serves an .ics file. The check subscribes to it in Settings, sees its events
# in Today and Upcoming and the next one on the Focus page, changes the file
# and refreshes, lets the clock pass 15 minutes and sees the next change come
# by itself, starts the app with the server stopped (its port closed) and sees
# everything work from what was read before, starts it with the server back
# and sees it read again, and compares after a restart.
#   pwsh -File scripts/check-calendars.ps1
# Nothing here reaches the network: the only server is on this computer. It
# sends no input through Windows and never takes the foreground.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-calendars')
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

cargo build --release -q -p flumen -p flumen-store -p flumen-calendar --bins --examples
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

$now = [DateTime]::Now
$today = $now.Date
function Day([DateTime]$d) { $d.ToString('yyyy-MM-dd', $invariant) }
function Stamp([DateTime]$d) { $d.ToString("yyyyMMdd'T'HHmmss", $invariant) }
function DateOnly([DateTime]$d) { $d.ToString('yyyyMMdd', $invariant) }

# Planning starts 25 minutes from now, so the Focus page names it.
$plan = $now.AddMinutes(25)
$plan = $plan.AddSeconds(-$plan.Second)
$planDay = Day $plan.Date
$tomorrow = $today.AddDays(1)
$review = $today.AddDays(3).AddHours(15)

function Write-Feed([string]$planTitle, [string]$extra = '') {
    $feed = "BEGIN:VCALENDAR`r`nVERSION:2.0`r`nPRODID:-//Flumen//Check//EN`r`nX-WR-CALNAME:Team`r`n" +
    "BEGIN:VEVENT`r`nUID:plan@check`r`nSUMMARY:$planTitle`r`nDTSTART:$(Stamp $plan)`r`nDURATION:PT30M`r`nEND:VEVENT`r`n" +
    "BEGIN:VEVENT`r`nUID:offsite@check`r`nSUMMARY:Offsite`r`nDTSTART;VALUE=DATE:$(DateOnly $tomorrow)`r`nEND:VEVENT`r`n" +
    "BEGIN:VEVENT`r`nUID:review@check`r`nSUMMARY:Review`r`nDTSTART:$(Stamp $review)`r`nDTEND:$(Stamp $review.AddHours(1))`r`n" +
    "RRULE:FREQ=WEEKLY;COUNT=3`r`nEND:VEVENT`r`n" + $extra + "END:VCALENDAR`r`n"
    [IO.File]::WriteAllText($feedPath, $feed, $utf8)
}

function Start-Server([int]$port = 0) {
    $psi = [Diagnostics.ProcessStartInfo]::new((Join-Path $examples 'ics_server.exe'))
    $psi.ArgumentList.Add($feedPath)
    if ($port) { $psi.ArgumentList.Add([string]$port) }
    $psi.RedirectStandardOutput = $true
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    for ($try = 0; $try -lt 20; $try++) {
        $p = [Diagnostics.Process]::Start($psi)
        $line = $p.StandardOutput.ReadLineAsync()
        if ($line.Wait(5000) -and $line.Result -match '^port=(\d+)$') {
            # Keep reading so its output never fills up.
            $null = $p.StandardOutput.ReadToEndAsync()
            return [pscustomobject]@{ Process = $p; Port = [int]$Matches[1] }
        }
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
        Start-Sleep -Milliseconds 500
    }
    throw "the .ics server didn't start on port $port"
}

# Each place's snapshots: tasks (the day strips), focus (the next event),
# settings (each calendar and Google).
function Read-Report([string[]]$lines) {
    $places = @{ tasks = [Collections.Generic.List[object]]::new(); focus = [Collections.Generic.List[object]]::new(); settings = [Collections.Generic.List[object]]::new() }
    $current = $null
    foreach ($line in $lines) {
        if ($line -match '^calendars snapshot=\d+ place=(\w+) lines=\d+') {
            $current = [Collections.Generic.List[string]]::new()
            $places[$Matches[1]].Add($current)
        } elseif ($line -match '^calendar-(tasks|focus|settings) (.*)$' -and $null -ne $current) {
            $current.Add($Matches[2])
        }
    }
    $places
}

function Save-Replay([string]$name, [object[]]$steps) {
    $t = 0
    $steps = foreach ($s in $steps) { foreach ($x in @($s)) { $x } }
    $timed = foreach ($s in $steps) {
        if ($s.Contains('pause')) { $t += $s.pause; continue }
        $s.at = $t; $t += 150; $s
    }
    $timed = @($timed) + @{ at = $t + 300; quit = $true }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
    $path
}

function Invoke-Flumen([string]$replay) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-focus')) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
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
    Read-Report @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

function Click([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth; clicks = 1 } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Pause([int]$ms) { @{ pause = $ms } }
# Settings' Calendars section, the third down its left side.
function Calendars { (Wait 'settings-section' 2), (Click 'settings-section' 2) }
function Settings { (Wait 'rail-gear'), (Click 'rail-gear'), (Calendars), (Wait 'calendar-row') }
function Today { (Key 'ctrl-4'), (Wait 'tasks-view' 0), (Click 'tasks-view' 0), (Pause 300) }
function Upcoming { (Key 'ctrl-4'), (Wait 'tasks-view' 1), (Click 'tasks-view' 1), (Pause 300) }
function Has($snapshot, [string]$day, [string]$time, [string]$title) {
    [bool]($snapshot | Where-Object { $_ -eq "day=$day time=`"$time`" title=`"$title`"" })
}
function Any-Has($snapshots, [string]$day, [string]$time, [string]$title) {
    [bool]($snapshots | Where-Object { Has $_ $day $time $title })
}

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$dir = Join-Path $Data 'work'
$feedPath = Join-Path $Data 'team.ics'
$seeded = & "$examples\seed.exe" $dir 3
if ($LASTEXITCODE -ne 0) { throw 'seeding failed' }
"seed: $seeded"
$planTime = $plan.ToString('HH:mm', $invariant)
$reviewDay = Day $review.Date

$server = Start-Server
try {
    $url = "http://127.0.0.1:$($server.Port)/team.ics"
    Write-Feed 'Planning'

    # 1-3. Subscribe in Settings, then see the events in Today, Upcoming, and Focus.
    # What isn't a link is refused with the keys still in the field.
    $r = Invoke-Flumen (Save-Replay 'subscribe' @(
            (Wait 'rail-gear'), (Click 'rail-gear'), (Calendars), (Wait 'calendar-link'), (Click 'calendar-link'),
            (Text 'not a link'), (Key 'enter'), (Wait 'calendar-refused'), (Key 'ctrl-a'), (Text $url), (Key 'enter'), (Pause 1500), (Wait 'calendar-row'), (Key 'escape'),
            (Upcoming), (Wait 'calendar-event'), (Today), (Key 'ctrl-3'), (Wait 'focus-next-event')
        ))
    $settings = $r.settings[-1]
    Check ([bool]($settings | Where-Object { $_ -match '^ics ix=0 name="Team" events=1 status="Read at' })) "1. a link pasted in Settings is subscribed and read: $($settings -join ' | ')"
    Check ((Any-Has $r.tasks $planDay $planTime 'Planning')) "2. Today shows the event on its day with its time"
    Check ((Any-Has $r.tasks (Day $tomorrow) 'All day' 'Offsite') -and (Any-Has $r.tasks $reviewDay '15:00' 'Review')) "3. Upcoming shows an all-day event and a repeating one on their days"
    $next = $r.focus[-1]
    Check ([bool]($next | Where-Object { $_ -match '^next="Planning in 2[4-6] min"$' })) "4. the Focus page names the next event: $next"

    # 5. A changed file shows after Refresh.
    Write-Feed 'Planning, moved'
    $r = Invoke-Flumen (Save-Replay 'refresh' @(
            (Settings), (Click 'calendar-refresh'), (Pause 1500), (Key 'escape'), (Today)
        ))
    Check (Has $r.tasks[-1] $planDay $planTime 'Planning, moved') "5. a change to the file shows after Refresh"

    # 6. Fifteen minutes later the next change comes by itself.
    Write-Feed 'Planning, final'
    $r = Invoke-Flumen (Save-Replay 'fifteen' @(
            (Today), (Pause 3000), @{ advance = '16m' }, (Pause 5000)
        ))
    Check (Has $r.tasks[-1] $planDay $planTime 'Planning, final') "6. a change shows by itself within 15 minutes"
} finally {
    if (-not $server.Process.HasExited) { Stop-Process -Id $server.Process.Id -Force }
}
$port = $server.Port

# 7. With the calendar unreachable, Flumen starts, shows what it read, and works.
$r = Invoke-Flumen (Save-Replay 'offline' @(
        (Settings), (Pause 5000), (Wait 'calendar-problem'), (Key 'escape'), (Today),
        (Click 'tasks-add'), (Text 'Works offline'), (Key 'enter'), (Wait 'task-row')
    ))
$settings = $r.settings[-1]
Check ([bool]($settings | Where-Object { $_ -match 'status="The calendar can.{1,3}t be reached' })) "7. with the port closed Settings says the calendar can't be reached: $($settings -join ' | ')"
Check (Has $r.tasks[-1] $planDay $planTime 'Planning, final') "8. the events read before still show, and a task can be added"
$dump = & "$examples\dump.exe" $dir 2>$null
Check ([bool]($dump | Where-Object { $_ -match 'Works offline' })) '8b. the task added offline is saved'

# 9. With the server back, the next start reads it again.
Write-Feed 'Planning, final' "BEGIN:VEVENT`r`nUID:retro@check`r`nSUMMARY:Retro`r`nDTSTART:$(Stamp $review.AddDays(-1).AddHours(-4))`r`nDURATION:PT1H`r`nEND:VEVENT`r`n"
$server = Start-Server $port
try {
    $retroDay = Day $review.AddDays(-1).Date
    $retroTime = $review.AddHours(-4).ToString('HH:mm', $invariant)
    $r = Invoke-Flumen (Save-Replay 'online' @(
            (Pause 2500), (Settings), (Pause 500), (Key 'escape'), (Today), (Upcoming)
        ))
    $settings = $r.settings[-1]
    Check (([bool]($settings | Where-Object { $_ -match 'status="Read at' })) -and (Any-Has $r.tasks $retroDay $retroTime 'Retro')) "9. with the server back Flumen reads it again and shows the new event"
    $before = @($r.tasks | ForEach-Object { $_ -join "`n" })

    # 10. A restart shows the same events.
    $r = Invoke-Flumen (Save-Replay 'restart' @((Today), (Upcoming)))
    $after = @($r.tasks | ForEach-Object { $_ -join "`n" })
    Check (($before[-1] -eq $after[-1]) -and (Any-Has $r.tasks $planDay $planTime 'Planning, final')) '10. after a restart Today and Upcoming show the same events'
} finally {
    if (-not $server.Process.HasExited) { Stop-Process -Id $server.Process.Id -Force }
}

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
"$($script:passes) passed, $($script:failures) failed"
if ($script:failures) { exit 1 }
