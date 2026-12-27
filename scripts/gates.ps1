# Runs the standing gates a change needs, side by side.
#   pwsh -File scripts/gates.ps1 [-All] [-Only <names>] [-List] [-Parallel <n>]
# With no switch it picks the gates whose paths match the files changed
# since the merge base with origin/main, uncommitted and untracked files
# included. -List prints what would run and why, and runs nothing.
#
# check runs first and alone, because it builds the binaries the others
# launch. The `beside` gates then run at most -Parallel at a time, and the
# `alone` gates last, one at a time. A gate that fails beside others is
# rerun once alone, and the summary names it if it passes then.
param(
    [switch]$All,
    [string[]]$Only,
    [switch]$List,
    # Measured when there were twelve gates: 265 s at 4 and 210 s at 6, every gate
    # passing with no rerun. The longest gate bounds the run, so more buys
    # little, and it costs: at 8 check-float took 188 s where it takes 135,
    # and nine at once failed two timing checks that pass alone,
    # check-focus's second (1071 ms, rule 990 to 1060) and check-canvas's
    # fill-in (19 of 20 views).
    [int]$Parallel = 6,
    # For check-gates.ps1: the files to treat as changed, repo-relative, in
    # place of git's, and a folder whose gates.psd1 and scripts stand in for
    # the standing gates.
    [string[]]$Changed,
    [string]$TestGates
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

# Paths that need no gate: documentation no crate reads.
$needNothing = @('docs/**', '**/*.md')
# Markdown the app embeds with include_str! (mcp/skill.rs), which the build
# and the skill's tests in check.ps1 read. $needNothing never skips it.
$embedded = @('crates/flumen/skill/**')
# Code only a Mac compiles, and what packs the app there. A change to them can't
# reach a Windows build, so it selects check alone, whatever the gates list.
$macOnly = @('crates/flumen/src/platform/macos/**', 'vendor/gpui-pre-apple/**',
    'installer/mac/**', 'scripts/build-mac-app.sh', '.github/workflows/mac-app.yml')

# Paths that every gate depends on: the model, the store and its examples
# the checks seed and dump with, the replay runner and the reports every
# check reads, the shell, the app's startup, and the shared helpers.
$everyGate = @('scripts/notes-bar.ps1',
    'Cargo.toml', 'Cargo.lock', 'crates/*/Cargo.toml', 'rust-toolchain*',
    'crates/flumen-model/**', 'crates/flumen-store/src/**', 'crates/flumen-store/migrations/**',
    'crates/flumen-store/examples/**', 'crates/flumen-store/fixtures/**',
    'crates/flumen/src/main.rs', 'crates/flumen/src/shell.rs', 'crates/flumen/src/tabs.rs', 'crates/flumen/src/tabs/**',
    'crates/flumen/src/replay.rs',
    'crates/flumen/src/editor/replay.rs', 'crates/flumen/src/report.rs', 'crates/flumen/src/clock.rs',
    'crates/flumen/src/theme.rs', 'crates/flumen/src/titlebar.rs', 'crates/flumen/src/rows.rs',
    'crates/flumen/src/text_field.rs', 'crates/flumen/src/loads.rs', 'crates/flumen/src/error_window.rs',
    'crates/flumen/src/platform.rs', 'crates/flumen/src/platform/shared.rs', 'crates/flumen/src/platform/windows/mod.rs', 'crates/flumen/src/platform/windows/desk.rs',
    'scripts/win.ps1', 'scripts/gates.ps1'
)

$editor = 'crates/flumen/src/editor/**'
$spaces = @('crates/flumen/src/spaces.rs', 'crates/flumen/src/spaces/**')
$tasks = @('crates/flumen/src/tasks.rs', 'crates/flumen/src/tasks/**', 'crates/flumen/src/picker.rs')
$timer = @('crates/flumen/src/focus_page.rs', 'crates/flumen/src/looks.rs', 'crates/flumen/src/session.rs', 'crates/flumen/src/ticker.rs', 'crates/flumen/src/chime.rs')
$float = @('crates/flumen/src/float/**', 'crates/flumen/src/platform/tray.rs', 'crates/flumen/src/settings.rs')
$voice = @('crates/flumen/src/voice.rs', 'crates/flumen/src/platform/windows/speech.rs', 'crates/flumen/src/reminders.rs', 'crates/flumen/src/settings.rs')
$pdf = @('crates/flumen/src/pdf/**', 'crates/flumen/build.rs', 'crates/flumen/examples/**', 'scripts/fetch-pdfium.ps1')

# The one list of standing gates. Run is one of:
#   first   runs before everything, alone, and a failure stops the run
#   beside  runs beside other gates
#   alone   runs after the others, with nothing beside it
#   session needs the real mouse and keyboard, so this script never runs it
# check is selected by any change outside $needNothing. Its paths are code
# only tests or a Mac compile, and a file among them selects only the gates that
# list it themselves, never through $everyGate. A Tag is a release the gate
# compares with, which the clone must have.
$gates = @(
    @{ Name = 'check'; Run = 'first'; Args = @()
        Paths = @($embedded, 'crates/*/tests/**', '**/*_tests.rs', 'crates/flumen-model/src/timer/tests.rs',
            'crates/flumen-model/src/library/fixture.rs', 'crates/*/src/platform/macos.rs',
            'scripts/fetch-pdfium.sh', 'spikes/**', 'scripts/check.ps1', 'scripts/check-gates.ps1', '.gitignore', '.gitattributes') }
    @{ Name = 'check-gates'; Run = 'beside'; Args = @()
        Paths = @('scripts/check-gates.ps1', 'crates/flumen/src/mcp/skill.rs') }
    @{ Name = 'check-crash'; Run = 'beside'; Args = @()
        Paths = @('crates/flumen-store/tests/crash.rs', 'crates/flumen-store/tests/support/**', 'scripts/check-crash.ps1') }
    @{ Name = 'check-ink'; Run = 'beside'; Args = @()
        Paths = @($editor, $spaces, 'scripts/check-ink.ps1') }
    @{ Name = 'check-canvas'; Run = 'beside'; Args = @()
        Paths = @($editor, $spaces, 'scripts/check-canvas.ps1') }
    @{ Name = 'check-tasks'; Run = 'beside'; Args = @()
        Paths = @($editor, $spaces, $tasks, 'scripts/check-tasks.ps1') }
    @{ Name = 'check-repeats'; Run = 'beside'; Args = @()
        Paths = @($tasks, 'scripts/check-repeats.ps1') }
    @{ Name = 'check-sessions'; Run = 'beside'; Args = @()
        Paths = @($timer, $tasks, $spaces, 'crates/flumen/src/session.rs', 'crates/flumen/src/capture.rs', 'scripts/check-sessions.ps1') }
    @{ Name = 'check-focus'; Run = 'beside'; Long = $true; Args = @()
        Paths = @($timer, $tasks, $spaces, $voice, 'scripts/check-focus.ps1') }
    @{ Name = 'check-slice'; Run = 'beside'; Args = @()
        Paths = @($editor, $spaces, $tasks, $timer, 'scripts/check-slice.ps1') }
    @{ Name = 'check-tags'; Run = 'beside'; Args = @()
        Paths = @($spaces, $editor, 'crates/flumen/src/picker.rs', 'scripts/check-tags.ps1') }
    @{ Name = 'check-cards'; Run = 'beside'; Args = @()
        Paths = @($editor, $spaces, 'scripts/check-cards.ps1') }
    @{ Name = 'check-card-faces'; Run = 'beside'; Args = @()
        Paths = @($editor, $spaces, 'scripts/check-card-faces.ps1') }
    @{ Name = 'check-review'; Run = 'beside'; Args = @()
        Paths = @($spaces, $editor, 'scripts/check-review.ps1') }
    @{ Name = 'check-search'; Run = 'beside'; Args = @()
        Paths = @('crates/flumen/src/search.rs', $editor, $spaces, $tasks, $float, 'scripts/check-search.ps1') }
    # A check that needs a second monitor runs whenever the PC has one, and
    # says NOT RUN on a PC with one; -TwoMonitors, for the run that must
    # prove both, is for a person to pass by hand.
    @{ Name = 'check-float'; Run = 'beside'; Long = $true; Args = @()
        Paths = @($float, $timer, 'crates/flumen/src/capture.rs', 'scripts/check-float.ps1', 'scripts/float/**') }
    @{ Name = 'check-connections'; Run = 'beside'; Args = @()
        Paths = @($editor, $spaces, 'scripts/check-connections.ps1') }
    @{ Name = 'check-drawing'; Run = 'beside'; Args = @()
        Paths = @($editor, $spaces, 'scripts/check-drawing.ps1') }
    @{ Name = 'check-tabs'; Run = 'beside'; Args = @()
        Paths = @($editor, $spaces, 'scripts/check-tabs.ps1') }
    @{ Name = 'check-notes'; Run = 'beside'; Args = @()
        Paths = @($editor, $spaces, $tasks, 'crates/flumen/src/capture.rs', 'scripts/check-notes.ps1') }
    @{ Name = 'check-toolbar'; Run = 'beside'; Args = @()
        Paths = @($editor, $spaces, 'scripts/check-toolbar.ps1') }
    @{ Name = 'check-images'; Run = 'beside'; Args = @()
        Paths = @($editor, $spaces, 'crates/flumen/src/images.rs', 'scripts/check-images.ps1', 'scripts/images/**') }
    @{ Name = 'check-code'; Run = 'beside'; Args = @()
        Paths = @($editor, 'crates/flumen/src/highlight.rs', 'crates/flumen/src/picker.rs', 'scripts/check-code.ps1') }
    @{ Name = 'check-export'; Run = 'beside'; Args = @()
        Paths = @($spaces, $editor, 'crates/flumen-model/src/export.rs', 'crates/flumen-store/src/export.rs', 'scripts/check-export.ps1') }
    @{ Name = 'check-calendars'; Run = 'beside'; Args = @()
        Paths = @('crates/flumen-calendar/**', 'crates/flumen/src/calendars.rs', 'crates/flumen/src/calendars/**',
            $tasks, $timer, 'crates/flumen/src/settings.rs', 'scripts/check-calendars.ps1') }
    @{ Name = 'check-backup'; Run = 'beside'; Args = @()
        Paths = @('crates/flumen/src/settings.rs', 'crates/flumen/src/main.rs', 'crates/flumen-store/src/backup.rs', 'scripts/check-backup.ps1') }
    @{ Name = 'check-save-fail'; Run = 'beside'; Args = @()
        Paths = @('crates/flumen/src/quit_ask.rs', 'crates/flumen/src/platform/session_end.rs',
            'crates/flumen/src/platform/windows/end_session.rs', 'crates/flumen/src/settings.rs',
            'crates/flumen/src/main.rs', 'crates/flumen/src/float/mod.rs', 'crates/flumen-store/src/writer.rs',
            'crates/flumen-store/src/backup.rs', 'scripts/check-save-fail.ps1') }
    # The crash test kills a real app at random points, so a slow neighbour
    # could move its delays off the replay and fail a run that is fine alone.
    # Twenty runs are a smoke of the same path the full 1,000 run takes by
    # hand; running it beside the others would make both it and the timing
    # gates that share the machine flaky.
    @{ Name = 'check-kills'; Run = 'alone'; Args = @('-Runs', '20')
        Paths = @('scripts/check-kills.ps1', 'crates/flumen-store/src/backup.rs',
            'crates/flumen-store/src/writer.rs', 'crates/flumen-store/src/lib.rs',
            'crates/flumen/src/main.rs', 'crates/flumen-store/examples/**') }
    @{ Name = 'check-replay'; Run = 'beside'; Args = @()
        Paths = @($float, 'scripts/check-replay.ps1') }
    # It builds the exe the other gates launch, as an installer build, which
    # can't replace it while one of them has it running.
    @{ Name = 'check-installer'; Run = 'alone'; Args = @(); Tag = 'flumen-v1.0.3'
        Paths = @('installer/**', 'scripts/build-installer.ps1', 'scripts/check-installer.ps1', 'scripts/fetch-pdfium.ps1') }
    @{ Name = 'check-pdfs'; Run = 'beside'; Args = @()
        Paths = @($pdf, $spaces, 'crates/flumen/src/settings.rs', 'crates/flumen/src/search.rs', 'scripts/check-pdfs.ps1') }
    @{ Name = 'check-restart'; Run = 'beside'; Args = @()
        Paths = @($editor, $spaces, $pdf, 'crates/flumen-model/src/export.rs', 'crates/flumen-store/src/**', 'scripts/check-restart.ps1') }
    @{ Name = 'check-pdf-notes'; Run = 'beside'; Args = @()
        Paths = @($pdf, $editor, 'crates/flumen/src/tabs.rs', 'crates/flumen-model/src/library/pdfs.rs', 'crates/flumen-store/src/rows.rs', 'scripts/check-pdf-notes.ps1') }
    @{ Name = 'check-keyboard'; Run = 'beside'; Args = @()
        Paths = @('crates/flumen/src/**', 'scripts/check-keyboard.ps1', 'scripts/keyboard/**') }
    @{ Name = 'check-a11y'; Run = 'beside'; Args = @()
        Paths = @('crates/flumen/src/**', 'scripts/check-a11y.ps1', 'scripts/a11y/**') }
    @{ Name = 'compare-pages'; Run = 'beside'; Args = @(); Tag = 'flumen-v1.0.0'
        Paths = @($editor, $spaces, 'scripts/compare-pages.ps1') }
    @{ Name = 'check-pages'; Run = 'session'; Args = @()
        Paths = @($editor, 'scripts/check-pages.ps1') }
    @{ Name = 'check-paging'; Run = 'session'; Args = @()
        Paths = @($editor, 'scripts/check-paging.ps1') }
    @{ Name = 'check-float-real'; Run = 'session'; Args = @()
        Paths = @($float, 'crates/flumen/src/platform/**', 'scripts/check-float-real.ps1') }
    @{ Name = 'measure-typing'; Run = 'session'; Args = @()
        Paths = @($editor, 'scripts/measure-typing.ps1') }
    @{ Name = 'measure-ink'; Run = 'session'; Args = @()
        Paths = @('crates/flumen/src/editor/ink.rs', 'crates/flumen/src/editor/painter.rs', 'scripts/measure-ink.ps1') }
    @{ Name = 'measure-canvas'; Run = 'session'; Args = @()
        Paths = @('crates/flumen/src/editor/canvas.rs', 'crates/flumen/src/editor/painter.rs', 'scripts/measure-canvas.ps1') }
    @{ Name = 'measure-images'; Run = 'session'; Args = @()
        Paths = @('crates/flumen/src/editor/image.rs', 'crates/flumen/src/editor/surface.rs', 'crates/flumen/src/editor/layout.rs', 'scripts/measure-images.ps1') }
    @{ Name = 'measure-pdfs'; Run = 'session'; Args = @()
        Paths = @('crates/flumen/src/pdf/view.rs', 'crates/flumen/src/pdf/engine.rs', 'scripts/measure-pdfs.ps1') }
    @{ Name = 'measure-startup'; Run = 'session'; Args = @()
        Paths = @('crates/flumen/src/main.rs', 'scripts/measure-startup.ps1') }
) | ForEach-Object {
    $own = @($_.Paths | ForEach-Object { $_ })
    $paths = if ($_.Run -in 'beside', 'alone') { $everyGate + $own } else { $own }
    [pscustomobject]@{ Name = $_.Name; Run = $_.Run; Long = [bool]$_.Long; Tag = $_.Tag; Args = $_.Args; Own = $own; Paths = $paths; Script = "scripts\$($_.Name).ps1" }
}
if ($TestGates) {
    $gates = @((Import-PowerShellDataFile (Join-Path $TestGates 'gates.psd1')).Gates | ForEach-Object {
            [pscustomobject]@{ Name = $_.Name; Run = $_.Run; Long = $false; Args = @($_.Args | Where-Object { $_ }); Own = @($_.Paths); Paths = @($_.Paths); Script = Join-Path $TestGates "$($_.Name).ps1" }
        })
}
$checkOnly = ($gates | Where-Object Name -eq 'check').Own

function Test-Glob([string]$path, [string]$glob) {
    $pattern = '^' + ([regex]::Escape($glob) -replace '\\\*\\\*/', '(.*/)?' -replace '\\\*\\\*', '.*' -replace '\\\*', '[^/]*' -replace '\\\?', '[^/]') + '$'
    $path -match $pattern
}
function Find-Glob([string]$path, [string[]]$globs) {
    foreach ($glob in $globs) { if (Test-Glob $path $glob) { return $glob } }
    $null
}

function Get-ChangedFiles {
    $base = git merge-base HEAD origin/main
    if ($LASTEXITCODE -ne 0) { throw 'no merge base with origin/main' }
    $files = @(git diff --name-only --no-renames $base) + @(git ls-files --others --exclude-standard)
    @($files | Where-Object { $_ } | Sort-Object -Unique)
}

# Each gate maps to why it runs. A path no gate lists runs every gate.
$why = [ordered]@{}
$session = [ordered]@{}
$runnable = @($gates | Where-Object Run -ne 'session')
if ($All) {
    foreach ($g in $runnable) { $why[$g.Name] = '-All' }
} elseif ($Only) {
    # pwsh -File passes `-Only a,b` as one string.
    foreach ($name in $Only -split ',') {
        $g = $gates | Where-Object { $_.Name -eq $name -or $_.Name -eq "check-$name" }
        if (-not $g) { throw "no gate named $name. Gates: $(($runnable.Name) -join ', ')" }
        if ($g.Run -eq 'session') { throw "$($g.Name) needs a session at the PC. Run it by hand." }
        $why[$g.Name] = '-Only'
    }
} else {
    # pwsh -File passes `-Changed a,b` as one string.
    $changed = if ($Changed) { @($Changed -split ',') } else { Get-ChangedFiles }
    foreach ($file in $changed) {
        if ((Find-Glob $file $needNothing) -and -not (Find-Glob $file $embedded)) { continue }
        if (-not $why.Contains('check')) { $why['check'] = $file }
        if (Find-Glob $file $macOnly) { continue }
        $hit = $false
        $testOnly = [bool](Find-Glob $file $checkOnly)
        foreach ($g in $runnable) {
            $glob = Find-Glob $file $(if ($testOnly) { $g.Own } else { $g.Paths })
            if (-not $glob) { continue }
            $hit = $true
            if (-not $why.Contains($g.Name)) { $why[$g.Name] = "$file ($glob)" }
        }
        foreach ($g in $gates | Where-Object Run -eq 'session') {
            $glob = Find-Glob $file $g.Paths
            if (-not $glob) { continue }
            $hit = $true
            if (-not $session.Contains($g.Name)) { $session[$g.Name] = "$file ($glob)" }
        }
        if (-not $hit) {
            foreach ($g in $runnable) { if (-not $why.Contains($g.Name)) { $why[$g.Name] = "$file (listed by no gate)" } }
        }
    }
    if (-not $changed) { 'No file differs from origin/main.' }
    elseif (-not $why.Count) { "Only docs changed ($($changed.Count) files). check.ps1 checks no doc, so no gate runs." }
}

$selected = @($runnable | Where-Object { $why.Contains($_.Name) })
if ($List) {
    foreach ($g in $selected) { '{0,-14} {1,-7} {2}' -f $g.Name, $g.Run, $why[$g.Name] }
    foreach ($name in $session.Keys) { '{0,-14} needs a session at the PC: {1}' -f $name, $session[$name] }
    exit 0
}
if (-not $selected) { exit 0 }
foreach ($g in $selected | Where-Object { $_.Tag }) {
    git rev-parse -q --verify "refs/tags/$($g.Tag)" | Out-Null
    if ($LASTEXITCODE -ne 0) { "$($g.Name) needs the release $($g.Tag), and this clone doesn't have that tag. Fetch the tags with: git fetch --tags"; exit 1 }
}

$logs = Join-Path ([IO.Path]::GetTempPath()) ("flumen-gates-{0:yyyyMMdd-HHmmss}-{1}" -f (Get-Date), $PID)
New-Item -ItemType Directory -Force $logs | Out-Null
"Logs in $logs"

$pwsh = (Get-Process -Id $PID).Path
# Plain text in the logs, so a thrown error's message reads as one line.
$env:NO_COLOR = '1'
$running = [Collections.Generic.List[object]]::new()
$results = [Collections.Generic.List[object]]::new()

# Whether a gate's script declares a -Data parameter, read from the script's
# own param block, so a comment, a string or a long header can't mislead it.
function Test-TakesData([string]$script) {
    $errors = $null
    $ast = [Management.Automation.Language.Parser]::ParseFile((Resolve-Path $script).Path, [ref]$null, [ref]$errors)
    if ($errors) { throw "$script does not parse: $($errors[0].Message)" }
    [bool]($ast.ParamBlock.Parameters | Where-Object { $_.Name.VariablePath.UserPath -eq 'Data' })
}

# The gates that take -Data get a folder of this run's own. Their default
# is one fixed folder under %TEMP%, which two checkouts running the same
# gate at once would share.
$takesData = @{}
foreach ($g in $selected) { $takesData[$g.Name] = Test-TakesData $g.Script }
$env:FLUMEN_FLOAT_SHOTS = Join-Path $logs 'float-shots'

# One command line from separate arguments. Start-Process joins an array
# with spaces and quotes nothing, so a path with a space would reach the
# gate as two arguments. Each one is quoted as the C runtime and .NET split
# a command line: backslashes double only before a quote or the closing one.
function Join-Arguments([string[]]$list) {
    @($list | ForEach-Object {
            if ($_ -and $_ -notmatch '[\s"]') { $_ }
            else { '"' + ($_ -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"' }
        }) -join ' '
}

function Start-Gate($gate, [string]$suffix) {
    $log = Join-Path $logs "$($gate.Name)$suffix.log"
    $data = if ($takesData[$gate.Name]) { @('-Data', (Join-Path $logs "data-$($gate.Name)$suffix")) } else { @() }
    $p = Start-Process $pwsh -PassThru -NoNewWindow -RedirectStandardOutput $log -RedirectStandardError "$log.err" `
        -ArgumentList (Join-Arguments (@('-NoProfile', '-File', $gate.Script) + $gate.Args + $data))
    $run = [pscustomobject]@{ Gate = $gate; Process = $p; Log = $log; Clock = [Diagnostics.Stopwatch]::StartNew(); Beside = $false }
    $script:running.Add($run)
    if ($script:running.Count -gt 1) { foreach ($r in $script:running) { $r.Beside = $true } }
}

# Waits for one running gate to end, and returns its result.
function Wait-Gate {
    while ($true) {
        foreach ($run in $script:running) {
            if (-not $run.Process.HasExited) { continue }
            $run.Process.WaitForExit()
            $run.Clock.Stop()
            $script:running.Remove($run) | Out-Null
            $err = Get-Content "$($run.Log).err" -Raw -ErrorAction SilentlyContinue
            if ($err) { Add-Content $run.Log "`n--- stderr ---`n$err" }
            Remove-Item "$($run.Log).err" -ErrorAction SilentlyContinue
            $result = [pscustomobject]@{
                Name = $run.Gate.Name; Gate = $run.Gate; Passed = $run.Process.ExitCode -eq 0
                Seconds = [math]::Round($run.Clock.Elapsed.TotalSeconds); Log = $run.Log; Beside = $run.Beside
            }
            Write-Host ('{0,-14} {1} {2,5} s' -f $result.Name, $(if ($result.Passed) { 'PASS' } else { 'FAIL' }), $result.Seconds)
            return $result
        }
        Start-Sleep -Milliseconds 250
    }
}

function Show-Failure($result) {
    "--- $($result.Name) failed. Full log: $($result.Log)"
    # A script's own FAIL lines, check.ps1's failed step and cargo's errors,
    # and a thrown error's message.
    $lines = @(Get-Content $result.Log | Where-Object { $_ -match '^FAIL |failed|^error|^\s+--> |panicked|^Exception|^\s+\|\s+[^\s~]' })
    $lines | Select-Object -First 40
    if ($lines.Count -gt 40) { "... $($lines.Count - 40) more in the log" }
}

$wall = [Diagnostics.Stopwatch]::StartNew()
try {
    foreach ($g in @($selected | Where-Object Run -eq 'first')) {
        Start-Gate $g ''
        $r = Wait-Gate
        $results.Add($r)
        if (-not $r.Passed) { Show-Failure $r; "Stopped: $($g.Name) failed, so the gates after it have nothing to run."; exit 1 }
    }
    # The gates marked Long start first. One of them started last would end
    # the run on its own, well after the others.
    $beside = @($selected | Where-Object Run -eq 'beside')
    $queue = [Collections.Generic.Queue[object]]::new([object[]]@(@($beside | Where-Object Long) + @($beside | Where-Object { -not $_.Long })))
    while ($queue.Count -or $running.Count) {
        while ($queue.Count -and $running.Count -lt [math]::Max(1, $Parallel)) { Start-Gate $queue.Dequeue() '' }
        $results.Add((Wait-Gate))
    }
    foreach ($r in @($results | Where-Object { -not $_.Passed -and $_.Beside })) {
        "Rerunning $($r.Name) alone, because it failed beside others."
        Start-Gate $r.Gate '.alone'
        $again = Wait-Gate
        $r | Add-Member -NotePropertyMembers @{ Alone = $again }
    }
    foreach ($g in @($selected | Where-Object Run -eq 'alone')) {
        Start-Gate $g ''
        $results.Add((Wait-Gate))
    }
} finally {
    foreach ($run in $running) { taskkill /T /F /PID $run.Process.Id 2>&1 | Out-Null }
}
$wall.Stop()

''
'{0,-14} {1,-7} {2,7}  {3}' -f 'Gate', 'Result', 'Seconds', 'Log'
$failed = 0
foreach ($r in $results) {
    if ($r.Passed) {
        '{0,-14} {1,-7} {2,7}  {3}' -f $r.Name, 'PASS', $r.Seconds, $r.Log
    } elseif ($r.Alone -and $r.Alone.Passed) {
        '{0,-14} {1,-7} {2,7}  {3}' -f $r.Name, 'FAIL', $r.Seconds, $r.Log
        '{0,-14} {1,-7} {2,7}  {3}' -f '', 'PASS', $r.Alone.Seconds, $r.Alone.Log
        "               PASSED ALONE AFTER FAILING BESIDE OTHERS"
    } else {
        $failed++
        '{0,-14} {1,-7} {2,7}  {3}' -f $r.Name, 'FAIL', $r.Seconds, $r.Log
        if ($r.Alone) { '{0,-14} {1,-7} {2,7}  {3}' -f '', 'FAIL', $r.Alone.Seconds, $r.Alone.Log }
    }
}
$own = ($results | ForEach-Object { $_.Seconds + $(if ($_.Alone) { $_.Alone.Seconds } else { 0 }) } | Measure-Object -Sum).Sum
"Wall time $([math]::Round($wall.Elapsed.TotalSeconds)) s. The gates' own seconds add up to $own s. -Parallel $Parallel."

foreach ($r in $results | Where-Object { -not $_.Passed }) {
    ''
    Show-Failure $r
    if ($r.Alone) {
        if ($r.Alone.Passed) { "$($r.Name) passed alone: $($r.Alone.Log)" } else { Show-Failure $r.Alone }
    }
}
# A passed gate's data is of no more use. A failed gate's stays beside its log.
foreach ($r in $results) {
    if ($r.Passed) { Remove-Item -Recurse -Force (Join-Path $logs "data-$($r.Name)") -ErrorAction SilentlyContinue }
    if ($r.Alone -and $r.Alone.Passed) { Remove-Item -Recurse -Force (Join-Path $logs "data-$($r.Name).alone") -ErrorAction SilentlyContinue }
}
if ($failed) { "$failed of $($results.Count) gates failed."; exit 1 }
"Every gate passed."
