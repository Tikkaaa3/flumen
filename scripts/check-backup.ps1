# The backup and restore gate: proves the app's Settings path for both.
# Seeds a data folder with Pages and Canvas Spaces, tasks, focus sessions,
# and images; backs it up through Settings; checks the zip holds the
# database and every image; changes the data; cancels a restore at its
# confirm and checks nothing changed; restores through Settings with the
# picker bypassed and the confirm confirmed, and lets the app restart;
# checks the restored data matches the backup and the old data is kept
# aside, then opens the app on the restored folder and reads its lists and a
# backup it makes. A zip from another app is then refused with no change.
#   pwsh -File scripts/check-backup.ps1
# It sends no input through Windows and never takes the foreground. Each
# launch passes --no-activate and --no-companion and drives the window with
# --replay, whose backup and restore steps answer the pickers directly.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-backup')
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Set-Location (Split-Path $PSScriptRoot -Parent)
. "$PSScriptRoot\notes-bar.ps1"

cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$utf8 = [Text.UTF8Encoding]::new($false)

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}

function Save-Replay([string]$name, [object[]]$steps, [switch]$NoQuit, [int]$gap = 150, [int]$quitAfter = 600) {
    $t = 0
    $timed = foreach ($s in $steps) { $s.at = $t; $t += $gap; $s }
    if (-not $NoQuit) { $timed = @($timed) + @{ at = $t - $gap + $quitAfter; quit = $true } }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
    Save-NoteRows $path $timed
    $path
}

function Stop-ChildFlumen([int]$parentId) {
    $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $parentId" -ErrorAction SilentlyContinue |
            Where-Object { $_.Name -eq 'flumen.exe' })
    foreach ($child in $children) {
        Stop-Process -Id $child.ProcessId -Force -ErrorAction SilentlyContinue
    }
}

function Wait-Restored([string]$dir, [int]$timeoutMs) {
    $parent = Split-Path $dir -Parent
    $leaf = Split-Path $dir -Leaf
    $deadline = [DateTime]::UtcNow.AddMilliseconds($timeoutMs)
    while ([DateTime]::UtcNow -lt $deadline) {
        $before = @(Get-ChildItem $parent -Directory -Filter "$leaf-before-restore-*" -ErrorAction SilentlyContinue |
                Where-Object {
                    (Test-Path (Join-Path $_.FullName 'flumen.db')) -and
                    -not (Test-Path (Join-Path $_.FullName 'restore-pending'))
                } |
                Sort-Object Name -Descending)
        if ($before.Count -ge 1 -and
            (Test-Path (Join-Path $dir 'flumen.db')) -and
            -not (Test-Path (Join-Path $dir 'restore-pending'))) {
            return $before[0].FullName
        }
        Start-Sleep -Milliseconds 100
    }
    $null
}

function Invoke-Flumen([string]$dir, [string]$replay, [string[]]$Extra = @(), [switch]$Restart) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    # The notes bar starts folded since M19a. These replays click its rows, so
    # each launch starts as someone who left it open, keeping the saved tabs.
    $barFile = Join-Path $dir 'tabs.json'
    & { New-Item -ItemType Directory -Force $dir | Out-Null
        $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
        $saved['notes_bar'] = $true
        [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--window-size', '1280x800', '--replay', $replay) + $Extra) {
        $psi.ArgumentList.Add($a)
    }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(120000)) { throw "flumen did not quit after $replay" }
        if ($Restart) {
            if (-not (Wait-Restored $dir 30000)) { throw 'the restarted Flumen never finished the restore' }
            # The child inherited this process's pipes, so it must close
            # them before the output below can end.
            Start-Sleep -Milliseconds 800
        }
        # Also for a run that should not restart: if it did, the child would
        # hold the pipes open and outlive the check.
        Stop-ChildFlumen $p.Id
        $errorText = $stderr.Result
        if ($p.ExitCode -ne 0 -or $errorText.Trim()) {
            throw "flumen exited $($p.ExitCode) after ${replay}: $errorText"
        }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
        Stop-ChildFlumen $p.Id
    }
    $lines = @($stdout.Result -split "`r?`n" | Where-Object { $_ })
    Assert-NoteRows $replay $lines
    $lines
}

function Get-Dump([string]$dir) {
    $dump = & "$examples\dump.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    @($dump)
}

function Get-DbCheck([string]$dir) {
    $check = & "$examples\check_db.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "check_db failed on $dir" }
    "$check"
}

function Get-ZipEntries([string]$zip) {
    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try { @($archive.Entries | ForEach-Object FullName) } finally { $archive.Dispose() }
}

function Get-ZipText([string]$zip, [string]$name) {
    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try {
        $entry = $archive.GetEntry($name)
        if (-not $entry) { throw "$zip has no $name" }
        $reader = [IO.StreamReader]::new($entry.Open())
        try { $reader.ReadToEnd() } finally { $reader.Dispose() }
    } finally { $archive.Dispose() }
}

function Expand-Zip([string]$zip, [string]$out) {
    Remove-Item -Recurse -Force $out -ErrorAction SilentlyContinue
    [IO.Compression.ZipFile]::ExtractToDirectory($zip, $out)
}

# A dump's lines without its views, and without the empty scratch note the app
# opens when there is no tab to come back to. Each launch here makes one and
# drops it as it quits, so a backup made while the app runs, and a folder the
# app was stopped on, hold it. Only one may be there, and only with no text: a
# second one, or one with a line in it, stays in and fails the comparison.
function Data-Lines($lines) {
    $lines = @($lines | Where-Object { $_ -notmatch '^view ' })
    for ($i = 0; $i + 1 -lt $lines.Count; $i++) {
        $ends = $i + 2 -ge $lines.Count -or $lines[$i + 2] -cmatch '^(space|task|session|card|completion) '
        if ($lines[$i] -ceq 'space "Untitled"' -and $lines[$i + 1] -ceq 'p [] ""' -and $ends) {
            return @($lines | Select-Object -SkipIndex $i, ($i + 1))
        }
    }
    $lines
}
function Task-Lines($lines) { @($lines | Where-Object { $_ -cmatch '^task ' }) }
function Session-Lines($lines) { @($lines | Where-Object { $_ -cmatch '^session ' }) }
function Space-Heads($lines) { @($lines | Where-Object { $_ -cmatch '^space ' }) }
$quoted = '("(?:[^"\\]|\\.)*")'
function Sorted([object[]]$items) { (@($items | Sort-Object) -join "`n") }
function Dump-Titles($lines, [string]$head) {
    Sorted @($lines | Where-Object { $_ -cmatch "^$head $quoted" -and $Matches[1] -cne '"Inbox"' } | ForEach-Object { $Matches[1] })
}
# The notes the app lists for a dump's folder: its own, and the empty scratch
# note the launch opens.
function Listed-Titles($lines) { Sorted @(@((Dump-Titles $lines 'space') -split "`n") + '"Untitled"') }
# The titles of the rows in the last snapshot of one --report-focus list,
# if it was drawn at or after $since. $like is what must follow the title.
function Shown-Titles($lines, [string]$list, [string]$row, [long]$since = 0, [string]$like = '') {
    $titles = @()
    $keep = $false
    foreach ($line in $lines) {
        if ($line -cmatch "^$list snapshot=.* unix-ms=(\d+)$") { $titles = @(); $keep = [long]$Matches[1] -ge $since }
        elseif ($keep -and $line -cmatch "^$row ix=\d+ .*?title=$quoted$like") { $titles += $Matches[1] }
    }
    Sorted $titles
}

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null

$dir = Join-Path $Data 'notes'
& "$examples\seed.exe" $dir --images 96 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed --images failed' }
& "$examples\seed.exe" $dir --tasks 20 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed --tasks failed' }
$images = @(Get-ChildItem (Join-Path $dir 'images') -File | Sort-Object Name | ForEach-Object Name)
$beforeDump = Get-Dump $dir
$beforeDb = Get-DbCheck $dir
Check ($images.Count -ge 4 -and @(Space-Heads $beforeDump | Where-Object { $_ -cmatch 'canvas' }).Count -ge 1 -and @(Task-Lines $beforeDump).Count -ge 10 -and @(Session-Lines $beforeDump).Count -ge 1 -and $beforeDb -like 'integrity=ok*') "the seed holds both layouts, tasks, sessions, and images ($($images.Count) images, $(@(Space-Heads $beforeDump).Count) Spaces, $(@(Task-Lines $beforeDump).Count) tasks, $(@(Session-Lines $beforeDump).Count) sessions)"

# Back up through Settings. Escape closes the page mid-backup, a fresh page
# must show the running job in its Backup section, and a second press must
# start nothing.
$zip = Join-Path $Data 'Flumen backup test.zip'
$steps = @(
    @{ backup = $zip; nowait = $true }
    @{ key = 'escape' }
    @{ wait = 'settings-closed' }
    @{ click = 'rail-gear' }
    # Backup is the fifth section, after General, Focus timer, Calendars, and AI apps.
    @{ wait = 'settings-section'; nth = 4 }
    @{ click = 'settings-section'; nth = 4 }
    @{ wait = 'settings-busy' }
    @{ click = 'settings-backup' }
    @{ wait = 'settings-backup-done' }
)
$run = Invoke-Flumen $dir (Save-Replay 'backup' $steps -gap 0 -quitAfter 500)
$ran = @($run | Where-Object { $_ -like 'replay step=*' })
Check ($ran.Count -eq @($steps).Count + 1) "the backup replay ran its step and quit ($($ran.Count) step lines)"
$busyIx = @(0..($steps.Count - 1) | Where-Object { $steps[$_].wait -eq 'settings-busy' })
$busyStep = if ($busyIx.Count -eq 1) {
    @($run | Where-Object { $_ -match "^replay step=$($busyIx[0]) wait unix-ms=\d+$" })
} else { @() }
Check ($busyIx.Count -eq 1 -and $busyStep.Count -eq 1) 'Settings reopened during the backup and showed its busy line'
$line = @($run | Where-Object { $_ -cmatch '^backup spaces=\d+ images=\d+ bytes=\d+ zip=.+$' })
$backupSpaces = 0; $backupImages = 0; $backupBytes = 0
if ($line.Count -eq 1 -and $line[0] -cmatch '^backup spaces=(\d+) images=(\d+) bytes=(\d+) zip=(.+)$') {
    $backupSpaces = [int]$Matches[1]; $backupImages = [int]$Matches[2]; $backupBytes = [int]$Matches[3]
}
Check ($line.Count -eq 1) "only one backup ran while Settings was closed and reopened ($($line.Count) backup lines)"
Check ($line.Count -eq 1 -and $backupImages -eq $images.Count -and $backupBytes -gt 0) "Back up now saved $backupSpaces Spaces, $backupImages images, and $backupBytes bytes ($(if ($line.Count) { $line[0] -replace ' zip=.*', '' }))"
Check (Test-Path $zip) "the zip is at the path the picker was answered with"

$entries = @(Get-ZipEntries $zip)
$missing = @($images | Where-Object { $entries -notcontains "images/$_" })
$zipImages = @($entries | Where-Object { $_ -like 'images/*' })
Check (($entries -contains 'manifest.json') -and ($entries -contains 'flumen.db') -and $missing.Count -eq 0 -and $zipImages.Count -eq $images.Count) "the zip holds manifest.json, flumen.db, and every image ($($entries.Count) entries, $($zipImages.Count) images)"
$manifest = Get-ZipText $zip 'manifest.json' | ConvertFrom-Json
# The scratch note the app opened for the launch is in the count.
$active = @(Space-Heads $beforeDump | Where-Object { $_ -notmatch '^space "Inbox"' }).Count + 1
Check ($manifest.app -eq 'flumen' -and [int]$manifest.format -eq 1 -and [int]$manifest.spaces -eq $active -and [int]$manifest.images -eq $images.Count) "the manifest names Flumen and the backup's counts ($($manifest.spaces) Spaces, $($manifest.images) images)"

$zipDir = Join-Path $Data 'zip-check'
Expand-Zip $zip $zipDir
$zipDump = Get-Dump $zipDir
$zipDb = Get-DbCheck $zipDir
Check (((Data-Lines $zipDump) -join "`n") -ceq ((Data-Lines $beforeDump) -join "`n")) "the database in the zip dumps as the folder did ($($zipDump.Count) lines)"
Check ($zipDb -like 'integrity=ok foreign-key-problems=0 task-problems=0' -and $zipDb -notlike '*missing-images=*') "the database in the zip is clean and every image it names is there ($zipDb)"
$sameBytes = @($images | Where-Object {
        $stored = Join-Path (Join-Path $zipDir 'images') $_
        (Test-Path $stored) -and ((Get-FileHash $stored).Hash -ceq (Get-FileHash (Join-Path (Join-Path $dir 'images') $_)).Hash)
    })
Check ($sameBytes.Count -eq $images.Count) "every image in the zip is byte for byte the stored file ($($sameBytes.Count) of $($images.Count))"

# Change the data after the backup, so a restore has something to undo.
& "$examples\seed.exe" $dir --tasks 30 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed --tasks for the change failed' }
$changedDump = Get-Dump $dir
Check ((@(Task-Lines $changedDump).Count -gt @(Task-Lines $beforeDump).Count)) "the data changed after the backup ($(@(Task-Lines $beforeDump).Count) to $(@(Task-Lines $changedDump).Count) tasks)"

# Cancel at the confirm, then open the Spaces list: nothing may change.
$siblings = @(Get-ChildItem $Data -Directory | ForEach-Object Name | Sort-Object)
$changedImages = @(Get-ChildItem (Join-Path $dir 'images') -File | Sort-Object Name | ForEach-Object Name)
$steps = @(
    @{ restore = $zip }
    @{ wait = 'settings-restore-confirm' }
    @{ click = 'settings-restore-cancel' }
    @{ wait = 'settings-restore' }
    @{ key = 'escape' }
    @{ wait = 'settings-closed' }
    @{ wait = 'tree-note' }
)
$run = Invoke-Flumen $dir (Save-Replay 'cancel' $steps) -Extra '--report-focus'
Check (@($run | Where-Object { $_ -like 'replay step=*' }).Count -eq @($steps).Count + 1) "the cancel replay opened the confirm, cancelled it, kept running, and quit"
$info = @($run | Where-Object { $_ -ceq "restore-info spaces=$backupSpaces images=$backupImages created_at=$($manifest.created_at)" })
Check ($info.Count -eq 1) "the confirm before Cancel showed the backup's date and counts ($(@($run | Where-Object { $_ -like 'restore-info *' }) -join ', '))"
Check (@($run | Where-Object { $_ -like 'restored *' }).Count -eq 0) 'Cancel restored nothing and did not restart the app'
$afterSiblings = @(Get-ChildItem $Data -Directory | ForEach-Object Name | Sort-Object)
$afterImages = @(Get-ChildItem (Join-Path $dir 'images') -File | Sort-Object Name | ForEach-Object Name)
Check (((Data-Lines (Get-Dump $dir)) -join "`n") -ceq ((Data-Lines $changedDump) -join "`n") -and ($afterImages -join ',') -ceq ($changedImages -join ',')) 'Cancel left the data folder untouched: every Space, task, and image'
Check (($afterSiblings -join ',') -ceq ($siblings -join ',') -and -not (Test-Path (Join-Path $dir 'restore-pending'))) "Cancel left no -before-restore- or staging folder and no restore-pending marker ($($afterSiblings -join ', '))"
$cancelLine = @($run | Where-Object { $_ -cmatch '^replay step=2 click unix-ms=\d+$' })
$cancelAt = if ($cancelLine.Count -eq 1 -and $cancelLine[0] -cmatch '(\d+)$') { [long]$Matches[1] } else { [long]::MaxValue }
# The notes bar shows the whole time, so the last list it drew is what it lists.
$shown = Shown-Titles $run 'spaces-list' 'spaces-row'
Check ($shown -and $shown -ceq (Listed-Titles $changedDump)) "after Cancel the app still lists the current Spaces, not the backup's ($($shown -replace "`n", ', '))"

# Restore through Settings, confirm the dialog, and let the app restart.
$steps = @(
    @{ restore = $zip }
    @{ wait = 'settings-restore-confirm' }
    @{ click = 'settings-restore-yes' }
)
$run = Invoke-Flumen $dir (Save-Replay 'restore' $steps -NoQuit) -Restart
$ran = @($run | Where-Object { $_ -like 'replay step=*' })
Check ($ran.Count -eq @($steps).Count) "the restore replay answered the picker, opened the confirm, and confirmed it ($($ran.Count) step lines)"
$info = @($run | Where-Object { $_ -cmatch '^restore-info spaces=\d+ images=\d+ created_at=\d+$' })
$infoSpaces = 0; $infoImages = 0; $infoCreatedAt = 0
if ($info.Count -eq 1 -and $info[0] -cmatch '^restore-info spaces=(\d+) images=(\d+) created_at=(\d+)$') {
    $infoSpaces = [int]$Matches[1]; $infoImages = [int]$Matches[2]; $infoCreatedAt = [long]$Matches[3]
}
$restored = @($run | Where-Object { $_ -cmatch '^restored before=.+$' })
$beforeDir = if ($restored.Count -eq 1 -and $restored[0] -cmatch '^restored before=(.+)$') { $Matches[1] } else { '' }
Check ($info.Count -eq 1 -and $infoSpaces -eq $backupSpaces -and $infoImages -eq $backupImages -and $infoCreatedAt -eq [long]$manifest.created_at -and $beforeDir -and (Test-Path $beforeDir)) "the confirm showed the backup's date and counts ($infoSpaces Spaces, $infoImages images, created_at=$infoCreatedAt), the app restarted into it, and it named the old folder ($(if ($info.Count) { $info[0] }))"

$restoredDump = Get-Dump $dir
$restoredDb = Get-DbCheck $dir
Check (((Data-Lines $restoredDump) -join "`n") -ceq ((Data-Lines $beforeDump) -join "`n")) "the restored data matches the backup: Spaces, blocks, tasks, sessions, and views ($($restoredDump.Count) lines)"
Check ($restoredDb -like 'integrity=ok foreign-key-problems=0 task-problems=0' -and $restoredDb -notlike '*missing-images=*') "the restored database is clean and every image it names is there ($restoredDb)"
$restoredImages = @(Get-ChildItem (Join-Path $dir 'images') -File | Sort-Object Name | ForEach-Object Name)
$sameRestored = @($images | Where-Object {
        $file = Join-Path (Join-Path $dir 'images') $_
        (Test-Path $file) -and ((Get-FileHash $file).Hash.ToLowerInvariant() -ceq $_)
    })
Check (($restoredImages -join ',') -ceq ($images -join ',') -and $sameRestored.Count -eq $images.Count) "the restored folder holds every image from the backup, unchanged ($($restoredImages.Count) files)"

$keptDump = Get-Dump $beforeDir
$keptDb = Get-DbCheck $beforeDir
Check (((Data-Lines $keptDump) -join "`n") -ceq ((Data-Lines $changedDump) -join "`n")) "the old data was kept aside, not deleted, with the change made after the backup ($(@(Task-Lines $keptDump).Count) tasks)"
Check ($keptDb -like 'integrity=ok*' -and $keptDb -notlike '*missing-images=*') "the kept-aside folder is clean and has its images ($keptDb)"

# Open the app on the restored folder: its lists, and a backup it makes,
# must show the backup's Spaces, tasks, and images.
$again = Join-Path $Data 'after restore.zip'
$steps = @(
    @{ wait = 'tree-note' }
    @{ key = 'ctrl-4' }
    @{ wait = 'task-row' }
    @{ backup = $again }
    @{ wait = 'settings-backup-done' }
)
$run = Invoke-Flumen $dir (Save-Replay 'reopen' $steps) -Extra '--report-focus'
Check (@($run | Where-Object { $_ -like 'replay step=*' }).Count -eq @($steps).Count + 1) "the app opened on the restored folder, ran its steps, and quit"
$shown = Shown-Titles $run 'spaces-list' 'spaces-row'
Check ($shown -and $shown -ceq (Listed-Titles $beforeDump)) "the reopened app lists the backup's Spaces ($($shown -replace "`n", ', '))"
$shown = Shown-Titles $run 'tasks' 'task-row' -like ' done=false '
$expected = Dump-Titles $beforeDump 'task open'
Check ($shown -and $shown -ceq $expected) "the reopened app lists the backup's open tasks ($(@($shown -split "`n").Count) rows, $(@($expected -split "`n").Count) expected)"
$shown = Shown-Titles $run 'tasks' 'task-row' -like ' done=true '
$expected = Dump-Titles $beforeDump 'task done'
Check ($shown -and $shown -ceq $expected) "and its finished tasks in Done ($(@($shown -split "`n").Count) rows)"
$line = @($run | Where-Object { $_ -cmatch '^backup spaces=\d+ images=\d+ ' })
Check ($line.Count -eq 1 -and $line[0] -cmatch "^backup spaces=$backupSpaces images=$($images.Count) ") "the reopened app backs up the backup's Space and image counts ($($line -replace ' zip=.*', ''))"

# A zip from another app is refused, and nothing changes.
$badDir = Join-Path $Data 'not-flumen'
New-Item -ItemType Directory -Force $badDir | Out-Null
[IO.File]::WriteAllText((Join-Path $badDir 'manifest.json'), '{"app":"other","format":1,"schema":1,"created_at":0,"spaces":0,"images":0}', $utf8)
[IO.File]::WriteAllText((Join-Path $badDir 'flumen.db'), 'not a Flumen database', $utf8)
$badZip = Join-Path $Data 'not-flumen.zip'
[IO.Compression.ZipFile]::CreateFromDirectory($badDir, $badZip)
$siblings = @(Get-ChildItem (Split-Path $dir -Parent) -Directory | ForEach-Object Name | Sort-Object)
$steps = @(
    @{ restore = $badZip }
    @{ wait = 'settings-restore-error' }
)
$run = Invoke-Flumen $dir (Save-Replay 'refuse' $steps)
Check (@($run | Where-Object { $_ -like 'replay step=*' }).Count -eq @($steps).Count + 1) "the refusal replay ran its steps and quit"
$refused = @($run | Where-Object { $_ -cmatch '^restore-refused reason=.+$' })
Check ($refused.Count -eq 1) "a non-Flumen zip is refused and Settings says why ($(if ($refused.Count) { $refused[0] }))"
$afterDump = Get-Dump $dir
$afterSiblings = @(Get-ChildItem (Split-Path $dir -Parent) -Directory | ForEach-Object Name | Sort-Object)
$afterImages = @(Get-ChildItem (Join-Path $dir 'images') -File | Sort-Object Name | ForEach-Object Name)
Check (((Data-Lines $afterDump) -join "`n") -ceq ((Data-Lines $restoredDump) -join "`n") -and (($afterImages -join ',') -ceq ($restoredImages -join ',')) -and (($afterSiblings -join ',') -ceq ($siblings -join ','))) "the refused zip changed nothing: no data, image, or folder"

# A save or open dialog that fails to open says so in Settings.
$steps = @(
    @{ backup = @{ fails = 'no save dialog for the test' } }
    @{ wait = 'settings-dialog-error' }
    @{ restore = @{ fails = 'no open dialog for the test' } }
    @{ wait = 'settings-dialog-error' }
)
$run = Invoke-Flumen $dir (Save-Replay 'dialogs' $steps)
Check (@($run | Where-Object { $_ -like 'replay step=*' }).Count -eq @($steps).Count + 1) "the dialog replay ran its steps and quit"
$failedDialogs = @($run | Where-Object { $_ -like 'dialog-failed *' })
Check ($failedDialogs.Count -eq 2 -and $failedDialogs[0] -ceq "dialog-failed text=`"Couldn$([char]0x2019)t open the save dialog: no save dialog for the test`"") "Back up now says its save dialog failed to open ($(if ($failedDialogs.Count) { $failedDialogs[0] }))"
Check ($failedDialogs.Count -eq 2 -and $failedDialogs[1] -ceq "dialog-failed text=`"Couldn$([char]0x2019)t open the file dialog: no open dialog for the test`"") "Restore from backup says its open dialog failed to open ($(if ($failedDialogs.Count -ge 2) { $failedDialogs[1] }))"
Check (@($run | Where-Object { $_ -like 'backup spaces=*' -or $_ -like 'restore-info *' -or $_ -like 'restore-refused *' }).Count -eq 0) 'neither failed dialog started a backup or a restore'

if ($script:failures -gt 0) {
    "check-backup failed: $($script:failures) of $($script:passes + $script:failures) checks (data kept in $Data)"
    exit 1
}
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
"check-backup passed: $($script:passes) checks"
