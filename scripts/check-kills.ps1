# The crash test: kills the running app at random points in a replay that
# keeps editing, then checks the data folder opens clean, dumps whole, and
# the app itself reopens it. Every 10th run also stages a pending restore
# with the backup code Settings uses, and kills the launch that finishes the
# swap.
#   pwsh -File scripts/check-kills.ps1 [-Runs 1000] [-Seed 1234]
# The seed defaults to a random value and is always printed, so a failed
# run can be repeated. Each run copies the seeded template, launches the
# release flumen.exe with --replay against its own folder, waits a random
# 50 ms to 4 s so kills land in startup, the first edits, and steady
# editing, and kills the process through its own handle. It then opens the
# folder with check_db.exe, requiring SQLite's integrity check, an empty
# foreign-key check, the task rules, and, on a non-restore run, row counts
# that differ from the template's, so the kill hit while edits were being
# saved; relaunches the app with --exit-after-first-frame, requiring it to
# reach its first frame and exit 0; dumps every Space, requiring the dump
# to load them all; and for a restore run requires the folder to be the
# restored backup with the restore marker gone, because stage_restore
# always stages a complete restore before the launch. A restore folder's
# first check recovers a copy the way the next launch will, because a kill
# inside that launch's switch from the backup's rollback journal to WAL can
# leave SQLite's hot journal, which is a state the next launch rolls back
# rather than damage; every check after the relaunch still reads the folder
# itself. A summary then
# asserts the kills really landed while the replay was editing, that
# enough of those left edits on disk, and that every restore run ended on
# the backup: one that ends on the old data was rolled back or dropped.
# Failures keep a copy of the folder under the
# temp dir and print one line with the run number, seed, delay, and reason.
# Passing runs' folders are removed.
# It sends no input through Windows and never takes the foreground.
param(
    [int]$Runs = 1000,
    [Nullable[int]]$Seed,
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-kills')
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Set-Location (Split-Path $PSScriptRoot -Parent)

# The launch a run is holding, so Ctrl+C and a terminating error can always
# kill it before the script leaves a flumen.exe working on a folder it is
# about to check.
$script:heldLaunch = $null

# A hard kill is TerminateProcess, as a crash is, not a window close. It
# goes through the process handle, so a recycled PID can never be hit.
function Stop-FlumenHard($launch) {
    $proc = $launch.Process
    try {
        if (-not $proc.HasExited) { $proc.Kill() }
    } catch { }
    $proc.WaitForExit(10000) | Out-Null
    $proc.HasExited
}

function Stop-HeldLaunch {
    $launch = $script:heldLaunch
    $script:heldLaunch = $null
    if ($null -eq $launch) { return }
    Stop-FlumenHard $launch | Out-Null
}

trap {
    Stop-HeldLaunch
    "check-kills stopped: $($_.Exception.Message)"
    exit 1
}

if ($Runs -lt 1) { throw '-Runs must be 1 or more' }
if ($null -eq $Seed) {
    $Seed = [Random]::new().Next(1, [int]::MaxValue)
}
$masterSeed = [int]$Seed
$rng = [Random]::new($masterSeed)
$utf8 = [Text.UTF8Encoding]::new($false)

cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$seedExe = Join-Path $examples 'seed.exe'
$dumpExe = Join-Path $examples 'dump.exe'
$checkDbExe = Join-Path $examples 'check_db.exe'
$stageRestoreExe = Join-Path $examples 'stage_restore.exe'

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$runsDir = Join-Path $Data 'runs'
$failedDir = Join-Path $Data 'failed'
$template = Join-Path $Data 'template'
$backupSource = Join-Path $Data 'backup-source'
$zip = Join-Path $Data 'backup.zip'
$replayPath = Join-Path $Data 'keep-editing.json'
New-Item -ItemType Directory -Force $runsDir | Out-Null

"check-kills seed=$masterSeed runs=$Runs data=$Data"

function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Click([string]$probe, [int]$nth = 0, [int]$clicks = 1) { @{ click = $probe; nth = $nth; clicks = $clicks } }
function RightClick([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth; button = 'right' } }
function Block([int]$block, [int]$offset, [double]$dx = 0, [double]$dy = 13) { [ordered]@{ block = $block; offset = $offset; dx = $dx; dy = $dy } }
function View([double]$x, [double]$y) { [ordered]@{ x = $x; y = $y } }

function Save-Replay([string]$path, [object[]]$steps, [int]$gap = 50) {
    $t = 0
    $timed = foreach ($s in $steps) { $s.at = $t; $t += $gap; $s }
    $timed = @($timed) + @{ at = $t - $gap + 500; quit = $true }
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 8 -Compress), $utf8)
    @($timed).Count
}

# Makes a note from the notes bar's + menu and names it.
function New-Note([string]$kind, [string]$name) {
    (Click 'notes-new'), (Wait $kind), (Click $kind), (Wait 'note-name'), (Key 'f2'), (Text $name), (Key 'enter')
}

# The replay keeps typing, drawing, promoting lines, ticking tasks, making,
# renaming, and trashing notes on both layouts, and writing scratch notes for
# about 6 seconds, past the longest delay a run may use.
$steps = @(
    (Wait 'notes-new')
    (New-Note 'new-pages' 'Kill test pages')
    (Text '[] Kill task one'), (Key 'enter'), (Key 'backspace')
    (Text 'A paragraph typed while the harness watches for a clean kill.'), (Key 'enter')
    (Text 'Second paragraph with more words to save.'), (Key 'enter')
    (Text '[] Kill task two'), (Key 'enter')
    (Text 'Third paragraph after a checklist line.')
    (Key 'ctrl-d')
    @{ down = (Block 2 4) }, @{ move = (Block 2 8 0 35) }, @{ move = (Block 2 12 0 17) }, @{ up = (Block 2 16 0 17) }
    (Key 'escape')
    @{ down = (Block 0 4) }, @{ up = (Block 0 4) }
    (Key 'ctrl-shift-enter'), (Wait 'line-mark' 0)
    @{ down = (Block 0 0 -17) }, @{ up = (Block 0 0 -17) }
    (Key 'ctrl-4'), (Wait 'tasks-add')
    (Click 'tasks-add'), (Text 'Kill typed task'), (Key 'enter'), (Wait 'task-row' 1)
    (Click 'task-check' 0)
    (Key 'ctrl-1'), (Wait 'note-name')
    (Text 'Capture during the kill test.'), (Key 'enter')
    (Key 'ctrl-2'), (Wait 'notes-new')
    (New-Note 'new-canvas' 'Kill test canvas')
    @{ down = (View 300 200) }, @{ up = (View 300 200) }
    (Text 'Words in a canvas box.'), (Key 'enter'), (Text 'A second line in the box.')
    (Key 'ctrl-d')
    @{ down = (View 300 400) }, @{ move = (View 360 430) }, @{ move = (View 400 380) }, @{ up = (View 450 420) }
    (Key 'escape')
    @{ down = (View 500 500) }, @{ up = (View 500 500) }
    (Text 'Another box of words.'), (Key 'enter'), (Text 'with a second line.')
    # The newest note is the bar's first row, so row 0 is the canvas.
    (RightClick 'tree-note' 0), (Wait 'row-menu-rename'), (Click 'row-menu-rename'), (Wait 'row-rename-field' 0)
    (Text 'Renamed Canvas'), (Key 'enter')
    (RightClick 'tree-note' 0), (Wait 'row-menu-trash'), (Click 'row-menu-trash'), (Wait 'tree-note')
    (New-Note 'new-pages' 'Kill pages two')
    (Text '[] Toggle me'), (Key 'enter'), (Key 'backspace'), (Text 'Typing in the replacement Space while saves run.')
    @{ down = (Block 0 0 -17) }, @{ up = (Block 0 0 -17) }
    (Key 'ctrl-4'), (Wait 'tasks-add'), (Click 'tasks-add'), (Text 'Another typed kill task'), (Key 'enter'), (Wait 'task-row' 0)
    (Click 'task-check' 0), (Click 'tasks-view' 2), (Wait 'tasks-done'), (Click 'tasks-view' 0), (Wait 'tasks-add')
    (Key 'ctrl-1'), (Wait 'note-name'), (Text 'A draft line that autosaves.'), (Key 'shift-enter'), (Text 'Second draft line.')
)
$stepCount = Save-Replay $replayPath $steps

# check_db prints one line when the folder is clean; the named tables add
# their row counts to it, so two folders' counts compare as plain strings.
# With -Recover the check opens a read-write copy of the database, so SQLite
# rolls back a hot journal the way the app's next launch will.
function Get-DbCheck([string]$dir, [string[]]$Tables = @(), [switch]$Recover) {
    $argv = @($dir)
    if ($Recover) { $argv += '--recover' }
    $argv += $Tables
    $text = (& $checkDbExe @argv 2>&1 | Out-String).Trim()
    $code = $LASTEXITCODE
    if ($code -ne 0) {
        return [pscustomobject]@{ Problem = "check_db exited ${code}: $text"; Line = $null }
    }
    if ($text -notmatch 'integrity=ok foreign-key-problems=0 task-problems=0') {
        return [pscustomobject]@{ Problem = "check_db: $text"; Line = $null }
    }
    if ($text -match 'missing-images=[1-9]') {
        return [pscustomobject]@{ Problem = "check_db: $text"; Line = $null }
    }
    [pscustomobject]@{ Problem = $null; Line = $text }
}

function Get-DbProblem([string]$dir, [switch]$Recover) {
    (Get-DbCheck $dir -Recover:$Recover).Problem
}

function Start-Flumen([string]$dir, [string[]]$Extra) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    # The notes bar starts folded since M19a. These replays click its rows, so
    # each launch starts as someone who left it open, keeping the saved tabs.
    $barFile = Join-Path $dir 'tabs.json'
    & { New-Item -ItemType Directory -Force $dir | Out-Null
        $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
        $saved['notes_bar'] = $true
        [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
    foreach ($a in @('--no-companion', '--no-activate', '--data-dir', $dir) + $Extra) {
        $psi.ArgumentList.Add($a)
    }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.StandardErrorEncoding = $utf8
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $launch = [pscustomobject]@{
        Process = $p
        Out = $p.StandardOutput.ReadToEndAsync()
        Err = $p.StandardError.ReadToEndAsync()
    }
    $script:heldLaunch = $launch
    $launch
}

function Wait-Flumen($launch, [int]$timeoutMs) {
    try {
        if (-not $launch.Process.WaitForExit($timeoutMs)) {
            Stop-FlumenHard $launch | Out-Null
            throw "flumen did not quit within $timeoutMs ms"
        }
    } finally {
        if (-not $launch.Process.HasExited) {
            Stop-FlumenHard $launch | Out-Null
        }
    }
    $code = $launch.Process.ExitCode
    $out = $launch.Out.Result
    $err = $launch.Err.Result
    $script:heldLaunch = $null
    $launch.Process.Dispose()
    [pscustomobject]@{
        Code = $code
        Out = $out
        Err = $err
    }
}

# The app's own launch on a killed folder must reach its first frame and
# exit 0, printing nothing on stderr.
function Get-ReopenProblem([string]$dir) {
    try {
        $run = Wait-Flumen (Start-Flumen $dir @('--exit-after-first-frame')) 15000
    } catch {
        return $_.Exception.Message
    }
    if ($run.Code -ne 0) {
        return "the relaunch exited $($run.Code): $($run.Err.Trim())"
    }
    if ($run.Err.Trim()) {
        return "the relaunch wrote to stderr: $($run.Err.Trim())"
    }
    if ($run.Out -notmatch 'app-ready-ms=[\d.]+ .*first-frame-ms=[\d.]+') {
        return "the relaunch reached no first frame: $($run.Out.Trim())"
    }
    return $null
}

function Get-DumpLines([string]$dir) {
    $lines = & $dumpExe $dir 2>$null
    if ($LASTEXITCODE -ne 0) { return $null }
    @($lines | Where-Object { $_ -and $_ -notmatch '^view ' })
}

# Seed one template the runs copy, a backup source with images, and the
# pending-restore zip made through the app's Settings path.
Write-Host '==> seed'
& $seedExe $template --document 6 2>$null | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed --document failed' }
& $seedExe $template --canvas 10 2>$null | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed --canvas failed' }
& $seedExe $template --tasks 12 2>$null | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed --tasks failed' }
# Images make the kept-aside check below live: every restore's old folder
# must still hold the template's images, not just its database.
& $seedExe $template --images 3 2>$null | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed --images failed' }
# A clean seed leaves no WAL, and a copied -shm would describe another
# process's shared memory.
Remove-Item -Force (Join-Path $template 'flumen.db-wal'), (Join-Path $template 'flumen.db-shm') -ErrorAction SilentlyContinue
# The counts that show a run's replay reached the disk. check_db prints
# them on the same line as its checks, so a killed folder and the template
# compare as plain strings.
$countTables = @('space', 'block', 'stroke', 'task')
$templateCheck = Get-DbCheck $template $countTables
if ($templateCheck.Problem) { throw "the template is not clean: $($templateCheck.Problem)" }
$templateCounts = $templateCheck.Line
$templateImages = @(Get-ChildItem (Join-Path $template 'images') -File -ErrorAction SilentlyContinue).Count
$templateDump = Get-DumpLines $template
if ($null -eq $templateDump) { throw 'dump failed on the template' }

& $seedExe $backupSource --cards 5 2>$null | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed --cards failed' }
& $seedExe $backupSource --images 2 2>$null | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed --images failed' }
Remove-Item -Force (Join-Path $backupSource 'flumen.db-wal'), (Join-Path $backupSource 'flumen.db-shm') -ErrorAction SilentlyContinue
$problem = Get-DbProblem $backupSource
if ($problem) { throw "the backup source is not clean: $problem" }
$backupDump = Get-DumpLines $backupSource
if ($null -eq $backupDump) { throw 'dump failed on the backup source' }

$backupReplay = Join-Path $Data 'backup.json'
Save-Replay $backupReplay @(@{ backup = $zip }) 0 | Out-Null
$run = Wait-Flumen (Start-Flumen $backupSource @('--replay', $backupReplay)) 120000
if ($run.Code -ne 0 -or $run.Err.Trim() -or -not (Test-Path $zip)) {
    throw "the backup launch failed: exit $($run.Code), $($run.Err.Trim())"
}

# Prove the replay runs whole and the restore zip stages and finishes on a
# clean copy before the random runs.
Write-Host '==> smoke'
$smoke = Join-Path $Data 'smoke'
Copy-Item -Recurse $template $smoke
$run = Wait-Flumen (Start-Flumen $smoke @('--replay', $replayPath)) 120000
if ($run.Code -ne 0 -or $run.Err.Trim()) {
    throw "the replay smoke run failed: exit $($run.Code), $($run.Err.Trim())"
}
$ran = @($run.Out -split "`r?`n" | Where-Object { $_ -like 'replay step=*' }).Count
if ($ran -ne $stepCount) { throw "the replay smoke run printed $ran of $stepCount step lines" }
$problem = Get-DbProblem $smoke
if ($problem) { throw "the replay smoke run left a bad database: $problem" }
# The runs below count kills while this replay edits, which means nothing
# unless the edits it makes are the ones that reach the disk.
$smokeDump = Get-DumpLines $smoke
if ($null -eq $smokeDump) { throw 'dump failed on the replay smoke run' }
$wanted = @(
    'space "Kill test pages"'
    'done [] "Kill task one"'
    'p [] "Second paragraph with more words to save."'
    'space "Kill pages two"'
    'p [] "Typing in the replacement Space while saves run."'
    'p [] "Capture during the kill test."'
    'p [] "Second draft line."'
)
$lost = @($wanted | Where-Object { $smokeDump -cnotcontains $_ -or $templateDump -ccontains $_ })
if ($lost) { throw "the replay smoke run saved no $($lost -join ', ')" }
foreach ($title in 'Kill typed task', 'Another typed kill task') {
    if (-not @($smokeDump | Where-Object { $_ -cmatch "^task (open|done) `"$title`" " })) { throw "the replay smoke run saved no task $title" }
}
$newStrokes = @($smokeDump | Where-Object { $_ -clike 'stroke *' }).Count - @($templateDump | Where-Object { $_ -clike 'stroke *' }).Count
if ($newStrokes -ne 1) { throw "the replay smoke run left $newStrokes new strokes on notes out of the Trash, not 1" }
if (@($smokeDump | Where-Object { $_ -cmatch '^space "(Kill test|Renamed) Canvas"' })) { throw 'the replay smoke run did not trash the canvas it renamed' }
Remove-Item -Recurse -Force $smoke

$smoke = Join-Path $Data 'smoke-restore'
Copy-Item -Recurse $template $smoke
& $stageRestoreExe $zip $smoke 2>$null | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'stage_restore failed on the backup zip' }
$problem = Get-ReopenProblem $smoke
if ($problem) { throw "the restore smoke launch failed: $problem" }
$problem = Get-DbProblem $smoke
if ($problem) { throw "the restore smoke launch left a bad database: $problem" }
$smokeDump = Get-DumpLines $smoke
if ($null -eq $smokeDump -or (($smokeDump -join "`n") -cne ($backupDump -join "`n"))) {
    throw 'the restore smoke launch did not leave the backup data'
}
$markers = @(Get-ChildItem $Data -Directory | Where-Object { $_.Name -like 'smoke-restore-before-restore-*' })
foreach ($marker in $markers) {
    if (Test-Path (Join-Path $marker.FullName 'restore-pending')) {
        throw 'the restore smoke launch left a pending marker'
    }
}
Get-ChildItem $Data -Directory | Where-Object { $_.Name -like 'smoke-restore*' } | Remove-Item -Recurse -Force

# A hard kill is TerminateProcess, as a crash is, not a window close;
# Stop-FlumenHard, at the top, goes through the process handle.

function Get-RunSiblings([string]$leaf) {
    @(Get-ChildItem $runsDir -Directory -ErrorAction SilentlyContinue |
            Where-Object {
                $_.Name -like "$leaf-before-restore-*" -or $_.Name -like "$leaf.restore-*"
            })
}

function Clear-Run([string]$dir, [string]$leaf) {
    Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
    foreach ($sibling in Get-RunSiblings $leaf) {
        Remove-Item -Recurse -Force $sibling.FullName -ErrorAction SilentlyContinue
    }
}

$script:failures = 0
$script:duringReplay = 0
$script:nonRestoreDuringReplay = 0
$script:editsOnDisk = 0
$script:restoredOld = 0
$script:restoredNew = 0
$script:progressAt = [Math]::Max(1, [Math]::Floor($Runs / 10))
$started = [Diagnostics.Stopwatch]::StartNew()

function Save-FailedRun([string]$leaf, [string]$out, [string]$err) {
    $keep = Join-Path $failedDir $leaf
    New-Item -ItemType Directory -Force $keep | Out-Null
    $dir = Join-Path $runsDir $leaf
    if (Test-Path $dir) {
        Copy-Item -Recurse $dir (Join-Path $keep 'data')
    }
    foreach ($sibling in Get-RunSiblings $leaf) {
        Copy-Item -Recurse $sibling.FullName (Join-Path $keep $sibling.Name)
    }
    if ($out -or $err) {
        [IO.File]::WriteAllText((Join-Path $keep 'output.txt'), "exit=$($script:lastCode)`n--- stdout ---`n$out`n--- stderr ---`n$err", $utf8)
    }
    $keep
}

for ($n = 1; $n -le $Runs; $n++) {
    $leaf = 'run-{0:d4}' -f $n
    $dir = Join-Path $runsDir $leaf
    $isRestore = ($n % 10) -eq 0

    # 50 ms to 4 s, weighted so most kills land in steady editing while
    # enough land in startup and the first edits: 25% 50-300, 25% 300-700,
    # 45% 700-2200, 5% 2200-4000. Half the restore runs kill very early,
    # while the pending marker and the swap are newest.
    $earlyRestore = $isRestore -and ((($n / 10) % 2) -eq 1)
    $roll = $rng.Next(100)
    $delay = if ($earlyRestore) {
        $rng.Next(50, 151)
    } elseif ($roll -lt 25) {
        $rng.Next(50, 301)
    } elseif ($roll -lt 50) {
        $rng.Next(300, 701)
    } elseif ($roll -lt 95) {
        $rng.Next(700, 2201)
    } else {
        $rng.Next(2200, 4001)
    }

    $out = ''
    $err = ''
    $problem = $null
    $script:lastCode = $null
    try {
        Copy-Item -Recurse $template $dir
        if ($isRestore) {
            $stage = (& $stageRestoreExe $zip $dir 2>&1 | Out-String).Trim()
            if ($LASTEXITCODE -ne 0 -or $stage -notmatch '^restore-info spaces=\d+ images=\d+ created_at=\d+$') {
                throw "stage_restore failed: $stage"
            }
        }

        $watch = [Diagnostics.Stopwatch]::StartNew()
        $launch = Start-Flumen $dir @('--replay', $replayPath)
        Start-Sleep -Milliseconds $delay
        # An app that left on its own is a replay that failed, not a kill;
        # counting it would let the test pass without ever killing an edit.
        if ($launch.Process.HasExited) {
            $out = $launch.Out.Result
            $err = $launch.Err.Result
            $script:lastCode = $launch.Process.ExitCode
            $script:heldLaunch = $null
            $launch.Process.Dispose()
            throw "flumen exited by itself after $($watch.ElapsedMilliseconds) ms, before its kill (exit $($script:lastCode)): $($err.Trim())"
        }
        $killed = Stop-FlumenHard $launch
        $out = $launch.Out.Result
        $err = $launch.Err.Result
        $script:lastCode = $launch.Process.ExitCode
        $script:heldLaunch = $null
        $launch.Process.Dispose()
        if (-not $killed) { throw 'the hard kill did not end the process' }
        # Process.Kill ends a process with exit code -1. Any other code means
        # it left between the check and the kill, however narrow that race.
        if ($script:lastCode -ne -1) {
            throw "flumen ended by itself (exit $($script:lastCode)) instead of dying on the kill: $($err.Trim())"
        }
        if ($err -match '(?m)^(flumen:|replay step=\d+ .* failed)') {
            throw "flumen reported a problem before its kill: $($err.Trim())"
        }
        $killedWhileEditing = $out -match '(?m)^replay step='
        if ($killedWhileEditing) {
            $script:duringReplay++
            if (-not $isRestore) { $script:nonRestoreDuringReplay++ }
        }

        if ($isRestore) {
            # Before the relaunch a restore may be between its two renames,
            # with the data folder absent and the old one named
            # <data>-before-restore-<stamp>. That is the state the next
            # launch recovers, so it is not itself a failure. A kill can also
            # land inside that launch's first open, in SQLite's switch from
            # the backup's rollback journal to WAL: it leaves a hot
            # flumen.db-journal that only a read-write open can roll back.
            # That is recovery, not damage, so the check makes and opens a
            # read-write copy instead of reading the folder as it was left;
            # every check after the relaunch still reads the folder itself.
            if (Test-Path (Join-Path $dir 'flumen.db')) {
                $problem = Get-DbProblem $dir -Recover
                if ($problem) { throw "the killed folder is not clean: $problem" }
            } else {
                $before = @(Get-RunSiblings $leaf | Where-Object { $_.Name -like "$leaf-before-restore-*" -and (Test-Path (Join-Path $_.FullName 'restore-pending')) })
                if ($before.Count -eq 0) {
                    throw 'the data folder is missing and no interrupted restore is beside it'
                }
            }
        } else {
            $check = Get-DbCheck $dir $countTables
            if ($check.Problem) { throw "the killed folder is not clean: $($check.Problem)" }
            # Counts that moved from the template are the proof the replay
            # reached the disk before this kill, not just the screen.
            if ($killedWhileEditing -and $check.Line -cne $templateCounts) { $script:editsOnDisk++ }
        }

        $problem = Get-ReopenProblem $dir
        if ($problem) { throw "the app did not reopen the killed folder: $problem" }
        # A Space that fails to load is a banner in the UI, so the first
        # frame alone proves little: dump loads every Space's document
        # through the store and fails the check when one will not load.
        $afterDump = Get-DumpLines $dir
        if ($null -eq $afterDump) { throw 'dump failed after the relaunch' }
        if ($afterDump.Count -eq 0) { throw 'dump printed no Space after the relaunch' }

        if ($isRestore) {
            if (Test-Path (Join-Path $dir 'restore-pending')) {
                throw 'the restore marker is still in the folder after the relaunch'
            }
            foreach ($sibling in Get-RunSiblings $leaf) {
                if (Test-Path (Join-Path $sibling.FullName 'restore-pending')) {
                    throw "the restore marker is still in $($sibling.Name) after the relaunch"
                }
            }
            $problem = Get-DbProblem $dir
            if ($problem) { throw "the restored folder is not clean: $problem" }
            if ((($afterDump -join "`n") -ceq ($backupDump -join "`n"))) {
                $script:restoredNew++
            } elseif ((($afterDump -join "`n") -ceq ($templateDump -join "`n"))) {
                $script:restoredOld++
            } else {
                throw 'the data after the restore matches neither the old folder nor the backup'
            }
            foreach ($sibling in Get-RunSiblings $leaf) {
                if ($sibling.Name -notlike "$leaf-before-restore-*") { continue }
                # The kept-aside old data is the user's way back, so it must
                # be whole: a folder without its database or images is a
                # failed restore, not a state to skip.
                if (-not (Test-Path (Join-Path $sibling.FullName 'flumen.db'))) {
                    throw "the kept-aside old folder $($sibling.Name) has no flumen.db"
                }
                if ($templateImages -gt 0) {
                    $keptImages = @(Get-ChildItem (Join-Path $sibling.FullName 'images') -File -ErrorAction SilentlyContinue).Count
                    if ($keptImages -lt $templateImages) {
                        throw "the kept-aside old folder $($sibling.Name) holds $keptImages of $templateImages images"
                    }
                }
                $problem = Get-DbProblem $sibling.FullName
                if ($problem) { throw "the kept-aside old folder is not clean: $problem" }
            }
        }
    } catch {
        $script:failures++
        # The snapshot and the next run need the folder quiet.
        Stop-HeldLaunch
        $keep = Save-FailedRun $leaf $out $err
        # keep-db and SQLite report on many lines; a run's failure is one line
        $reason = ($_.Exception.Message -replace '\s+', ' ').Trim()
        if ($reason.Length -gt 600) { $reason = $reason.Substring(0, 600) + '...' }
        "check-kills run $n seed=$masterSeed delay=${delay}ms failed: $reason (kept $keep)"
        Clear-Run $dir $leaf
        continue
    } finally {
        # A run that throws, or a Ctrl+C that arrives mid-run, must never
        # leave flumen.exe holding the folder the next check opens.
        Stop-HeldLaunch
    }

    Clear-Run $dir $leaf
    if ($n % $script:progressAt -eq 0) {
        $elapsed = $started.Elapsed.TotalSeconds
        "check-kills $n of $Runs runs, $($script:failures) failed, $([Math]::Round($elapsed, 1)) s"
    }
}

$elapsed = $started.Elapsed
$perRun = $elapsed.TotalSeconds / $Runs
# The proof the runs are worth anything: most kills must land while the
# replay is editing, enough of them must leave edits on disk, and every
# restore run must end on the restored backup, since stage_restore stages a
# complete restore before every launch. Tiny -Runs values need at least one
# of each, but only from three runs up, where a single kill can still be
# asked to hit the replay.
$expectedDuringReplay = if ($Runs -ge 3) { [Math]::Max(1, [Math]::Floor($Runs / 3)) } else { 0 }
$expectedRestores = [Math]::Floor($Runs / 10)
# A 50-run sample at seed 424242 left differing counts on 20 of its 32
# during-replay kills (62.5%), because a kill in the first half second
# lands before the first Space is saved. Requiring 40% keeps the proof
# strong with room for a slower machine, where more kills land in that gap.
# The gate smoke's 20 runs leave about 13 such kills, where 40% asks for 6
# and a good run fails by chance 9.8% of the time (binomial, n=13, p=0.6),
# so a run under 100 asks for only 25%: 4 of 13, a 0.8% chance. The
# 1,000-run test keeps 40%, where about 650 such kills ask for 260 and a
# good run falls short with probability 3e-25.
$editsFloor = if ($Runs -lt 100) { 1 / 4 } else { 2 / 5 }
$editsNeeded = if ($Runs -ge 3) { [Math]::Max(1, [Math]::Ceiling($script:nonRestoreDuringReplay * $editsFloor)) } else { 0 }
$restored = $script:restoredNew + $script:restoredOld
"check-kills runs=$Runs time=$([Math]::Round($elapsed.TotalSeconds, 1))s per-run=$([Math]::Round($perRun, 2))s kills-during-replay=$($script:duringReplay) needed=$expectedDuringReplay edits-on-disk=$($script:editsOnDisk) of-non-restore-replay-kills=$($script:nonRestoreDuringReplay) needed=$editsNeeded template-images=$templateImages restores=$restored new=$($script:restoredNew) old=$($script:restoredOld) needed=$expectedRestores"
$criteria = 0
if ($script:duringReplay -lt $expectedDuringReplay) {
    $criteria++
    "check-kills failed: only $($script:duringReplay) of $Runs kills landed during the replay, and $Runs runs need ${expectedDuringReplay}: the test never proved it killed the app while it was editing"
}
if ($script:editsOnDisk -lt $editsNeeded) {
    $criteria++
    "check-kills failed: only $($script:editsOnDisk) of $($script:nonRestoreDuringReplay) non-restore kills during the replay left row counts that differ from the template, and at least $editsNeeded must: the test never proved edits reached the disk"
}
if ($script:restoredNew -ne $expectedRestores) {
    $criteria++
    if ($script:restoredOld -gt 0) {
        "check-kills failed: $($script:restoredOld) restore runs ended on the old data, and $($script:restoredNew) of $expectedRestores ended with the backup: stage_restore staged a complete restore before every launch, so the old data can only mean finish_pending_restore rolled the restore back or dropped it"
    } else {
        "check-kills failed: $($script:restoredNew) of $expectedRestores restore runs ended with the backup"
    }
}
if ($script:failures -gt 0) {
    $criteria++
    "check-kills failed: $($script:failures) of $Runs runs"
}
if ($criteria -gt 0) { exit 1 }
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
"check-kills passed: $Runs of $Runs runs"
