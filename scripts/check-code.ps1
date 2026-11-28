# Proves code blocks in the running app: syntax colours and the language
# label. Seeds a Pages Space with one code block per language
# (seed --cards 2) and scrolls through it, and every language's block must
# colour bytes in each class its sample holds. Then picks a language from a
# block's label by clicking a row and by typing in the picker, undoes the
# second, restarts to find the languages kept, and types a code block with
# ``` on a canvas, which gets a label and takes a language from it.
#   pwsh -File scripts/check-code.ps1
# It sends no input through Windows and never takes the foreground, so it
# can run while someone else uses this PC. Every launch passes
# --no-activate and drives the window with --replay. A probe that hasn't
# painted fails the replay with exit code 3.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-code')
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Set-Location (Split-Path $PSScriptRoot -Parent)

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

function Get-Dump([string]$dir) {
    $dump = & "$examples\dump.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    @($dump)
}

# The code report, one snapshot per change, each with its blocks by index.
function Read-Report([string[]]$lines) {
    $snapshots = [Collections.Generic.List[object]]::new()
    $q = '"((?:[^"\\]|\\.)*)"'
    foreach ($line in $lines) {
        if ($line -match '^code snapshot=\d+ blocks=\d+$') {
            $snapshots.Add([pscustomobject]@{ Blocks = @{}; Picker = $null })
        } elseif ($line -match '^code-block block=(\d+) lang=(\S+) classes=(\S+)$') {
            $classes = @{}
            if ($Matches[3] -ne '-') {
                foreach ($pair in $Matches[3] -split ',') { $name, $bytes = $pair -split ':'; $classes[$name] = [int]$bytes }
            }
            $snapshots[$snapshots.Count - 1].Blocks[[int]$Matches[1]] = [pscustomobject]@{ Lang = $Matches[2]; Classes = $classes }
        } elseif ($line -match "^code-picker block=(\d+) query=$q rows=(\S*)$") {
            $snapshots[$snapshots.Count - 1].Picker = [pscustomobject]@{ Block = [int]$Matches[1]; Query = $Matches[2]; Rows = $Matches[3] }
        }
    }
    [pscustomobject]@{
        Snapshots = $snapshots.ToArray()
        Colored = @($lines | Where-Object { $_ -like 'code-colored *' }) -join ''
        Highlight = @($lines | Where-Object { $_ -like 'highlight-ms *' }) -join ''
        Steps = @($lines | Where-Object { $_ -like 'replay step=*' })
        Copies = @($lines | Where-Object { $_ -like 'clipboard-copy *' })
    }
}

# Each block's last state across the snapshots, by block index.
function Last-Blocks($report) {
    $last = @{}
    foreach ($s in $report.Snapshots) { foreach ($k in $s.Blocks.Keys) { $last[$k] = $s.Blocks[$k] } }
    $last
}

function Show-Block($b) { "$($b.Lang) $(($b.Classes.Keys | Sort-Object | ForEach-Object { "$($_):$($b.Classes[$_])" }) -join ',')" }

function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 120, [int]$quitAfter = 400) {
    $t = 0
    $timed = foreach ($s in $steps) {
        if ($s.Contains('pause')) { $t += $s.pause; continue }
        $s.at = $t; $t += $gap; $s
    }
    $timed = @($timed) + @{ at = $t - $gap + $quitAfter; quit = $true }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
    $path
}

function Invoke-Flumen([string]$dir, [string]$replay, [string[]]$Extra = @()) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--replay', $replay, '--report-code') + $Extra) { $psi.ArgumentList.Add($a) }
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
    if ($p.ExitCode -ne 0 -or $stderr.Result.Trim()) { throw "flumen exited $($p.ExitCode) after ${replay}: $($stderr.Result)" }
    Read-Report @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

function Ran($run, [object[]]$steps) { $run.Steps.Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1 }
function Click([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth; clicks = 1 } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Pause([int]$ms) { @{ pause = $ms } }

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null
$cards = Join-Path $Data 'cards'
$seeded = & "$examples\seed.exe" $cards --cards 2
if ($LASTEXITCODE -ne 0) { throw 'seed --cards failed' }
"seeded: $seeded"

# The seeded blocks: a heading, a paragraph, two cards, then one code block
# per language in CodeLang::ALL order, and the classes each sample holds.
$first = 4
$expected = [ordered]@{
    plain = @()
    rust = @('keyword', 'string', 'comment', 'function', 'constant', 'punctuation')
    python = @('keyword', 'string', 'comment', 'function', 'number', 'operator')
    js = @('keyword', 'string', 'comment', 'function', 'number', 'operator', 'punctuation')
    ts = @('keyword', 'string', 'comment', 'type', 'number', 'operator', 'punctuation')
    c = @('keyword', 'string', 'comment', 'type', 'function', 'number')
    cpp = @('keyword', 'string', 'comment', 'type', 'number', 'operator')
    csharp = @('keyword', 'string', 'comment', 'type', 'function', 'number', 'operator', 'punctuation')
    go = @('keyword', 'string', 'comment', 'type', 'function', 'number', 'operator')
    java = @('keyword', 'string', 'comment', 'type', 'function', 'number')
    json = @('string', 'number', 'constant')
    sql = @('keyword', 'string', 'comment', 'number', 'operator', 'punctuation')
    shell = @('keyword', 'string', 'comment', 'function', 'operator')
    html = @('keyword', 'string', 'comment', 'type', 'punctuation')
    css = @('keyword', 'string', 'comment', 'number', 'punctuation')
}

$steps = @(Pause 800) + @(1..7 | ForEach-Object { (Key 'pagedown'), (Pause 500) })
$scroll = Invoke-Flumen $cards (Save-Replay 'scroll' $steps) @('--report-latency')
Check (Ran $scroll $steps) "the scroll through the seeded Space ran all its steps and quit ($($scroll.Steps.Count) step lines)"
$last = Last-Blocks $scroll
$k = 0
foreach ($key in $expected.Keys) {
    $b = $last[$first + $k]
    $want = @($expected[$key])
    $missing = @($want | Where-Object { -not ($b -and $b.Classes[$_] -gt 0) })
    $ok = $b -and $b.Lang -eq $key -and $missing.Count -eq 0 -and ($want.Count -gt 0 -or $b.Classes.Count -eq 0)
    Check $ok "block $($first + $k) is $key and colours $(if ($want.Count) { $want -join ', ' } else { 'nothing' }) ($(if ($b) { Show-Block $b } else { 'never shown' }))"
    $k++
}
Check ($scroll.Colored -match '^code-colored frames=(\d+)$') "a frame painted every code block in view with current colours ($($scroll.Colored))"
"$($scroll.Highlight)"

$steps = @(
    Pause 600; Key 'ctrl-home'; Pause 300
    Wait 'code-label' 4; Click 'code-label' 4; Wait 'code-picker-item' 1; Click 'code-picker-item' 1; Pause 500
    Wait 'code-label' 5; Click 'code-label' 5; Wait 'code-picker-field'; Text 'pyth'; Pause 300; Key 'enter'; Pause 600
    Key 'ctrl-z'; Pause 600
)
$picked = Invoke-Flumen $cards (Save-Replay 'pick' $steps)
Check (Ran $picked $steps) "picking languages from the labels ran all its steps and quit ($($picked.Steps.Count) step lines)"
$typed = @($picked.Snapshots | Where-Object { $_.Picker -and $_.Picker.Query -eq 'pyth' })
Check ($typed.Count -ge 1 -and $typed[-1].Picker.Block -eq 5 -and $typed[-1].Picker.Rows -ceq 'Python') "typing in block 5's picker narrows it to Python ($(if ($typed.Count) { "$($typed[-1].Picker.Query) -> $($typed[-1].Picker.Rows)" }))"
function Langs($report, [int]$block) {
    $seen = [Collections.Generic.List[string]]::new()
    foreach ($s in $report.Snapshots) {
        $b = $s.Blocks[$block]
        if ($b -and ($seen.Count -eq 0 -or $seen[$seen.Count - 1] -ne $b.Lang)) { $seen.Add($b.Lang) }
    }
    $seen -join '>'
}
Check ((Langs $picked 4) -eq 'plain>rust') "a click on block 4's label and then on the Rust row makes it Rust ($(Langs $picked 4))"
Check ((Langs $picked 5) -eq 'rust>python>rust') "typing pyth and Enter in block 5's picker makes it Python, and Ctrl+Z brings Rust back ($(Langs $picked 5))"
$codes = @(Get-Dump $cards | Where-Object { $_ -match '^code:' } | ForEach-Object { ($_ -split ' ')[0] })
$keys = @($expected.Keys | ForEach-Object { "code:$_" })
$keys[0] = 'code:rust'
Check (($codes -join ' ') -ceq ($keys -join ' ')) "the file holds block 4 as Rust and every other block's language as seeded ($($codes -join ' '))"

# A code block's Copy shows with the caret in the block and copies its text,
# and the palette's Copy code block does the same from the keys. A replay
# copies to a clipboard of its own, which it prints, so the PC's clipboard
# is never touched.
$steps = @(
    Pause 600; Key 'ctrl-home'; Pause 300
    @{ down = @{ block = 6; offset = 2; dx = 0; dy = 0 } }; @{ up = @{ block = 6; offset = 2; dx = 0; dy = 0 } }; Pause 300
    Wait 'code-copy' 6; Click 'code-copy' 6; Pause 300
    Key 'ctrl-p'; Wait 'palette-field'; Text 'Copy code block'; Key 'enter'; Pause 300
)
$copied = Invoke-Flumen $cards (Save-Replay 'copy' $steps)
$sample = @(Get-Dump $cards | Where-Object { $_ -match '^code:python ' })[0]
$want = if ($sample -match '"(.*)"$') { $Matches[1] } else { '' }
$texts = @($copied.Copies | ForEach-Object { if ($_ -match '^clipboard-copy chars=\d+ text="(.*)"$') { $Matches[1] } })
Check ((Ran $copied $steps) -and $texts.Count -eq 2 -and $want -and $texts[0] -ceq $want -and $texts[1] -ceq $want) "Copy on the Python block and the palette's Copy code block each copy its text to the replay's clipboard ($($texts.Count) copies; $(if ($texts.Count) { $texts[0].Substring(0, [Math]::Min(30, $texts[0].Length)) }))"

$steps = @(Pause 1200)
$again = Invoke-Flumen $cards (Save-Replay 'again' $steps)
$reopened = Last-Blocks $again
Check ((Ran $again $steps) -and $reopened[4].Lang -eq 'rust' -and $reopened[5].Lang -eq 'rust' -and $reopened[5].Classes['keyword'] -gt 0) "after a restart block 4 and block 5 are Rust, and block 5 is coloured ($(Show-Block $reopened[4]); $(Show-Block $reopened[5]))"

$canvas = Join-Path $Data 'canvas'
& "$examples\seed.exe" $canvas --canvas 0 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed --canvas failed' }
$steps = @(
    Pause 500
    @{ down = @{ x = 300; y = 200 } }; @{ up = @{ x = 300; y = 200 } }
    Text '```'; Text 'let x = 1;'; Pause 300
    Wait 'code-label' 0; Click 'code-label' 0; Wait 'code-picker-field'; Text 'rust'; Key 'enter'; Pause 600
)
$drawn = Invoke-Flumen $canvas (Save-Replay 'canvas' $steps)
$fence = '```'
Check (Ran $drawn $steps) "typing a code block on a canvas and picking from its label ran all its steps and quit ($($drawn.Steps.Count) step lines)"
$box = Last-Blocks $drawn
Check ((Langs $drawn 0) -eq 'plain>rust' -and $box[0].Classes['keyword'] -gt 0) "$fence makes a Plain code block with a label on the canvas, and its label makes it Rust, coloured ($(Langs $drawn 0); $(Show-Block $box[0]))"
$stored = @(Get-Dump $canvas | Where-Object { $_ -match '^code:' })
Check ($stored.Count -eq 1 -and $stored[0] -like 'code:rust *"let x = 1;"') "the file holds the canvas's code block as Rust ($($stored -join ' / '))"

# The picker's field has the keys: Ctrl+Z and Ctrl+Backspace in it reach no
# editor binding. Before the picker opens, zz is typed at the end of the CSS
# block, so a Ctrl+Z that reached the editor would take it back, and a
# Ctrl+Backspace would delete a word there.
$leak = Join-Path $Data 'leak'
Copy-Item -Recurse $cards $leak
$css = $first + $expected.Count - 1
$before = @(Get-Dump $leak)
$steps = @(
    Pause 600; Key 'ctrl-end'; Text 'zz'; Pause 300
    Wait 'code-label' $css; Click 'code-label' $css; Wait 'code-picker-field'; Text 'ja'; Pause 300
    Key 'ctrl-z'; Key 'ctrl-backspace'; Pause 300; Key 'escape'; Pause 300
)
$leaked = Invoke-Flumen $leak (Save-Replay 'leak' $steps)
$typed = @($leaked.Snapshots | Where-Object { $_.Picker -and $_.Picker.Query -eq 'ja' })
Check ((Ran $leaked $steps) -and $typed.Count -ge 1 -and $typed[-1].Picker.Block -eq $css) "the picker on block $css opened and took the filter ja ($(if ($typed.Count) { "$($typed[-1].Picker.Query) -> $($typed[-1].Picker.Rows)" }))"
$after = @(Get-Dump $leak)
$want = @($before[0..($before.Count - 2)]) + ($before[-1] -replace '"$', 'zz"')
Check (($after -join "`n") -ceq ($want -join "`n")) "Ctrl+Z and Ctrl+Backspace in the language picker leave the document as typed, zz kept ($($after[-1].Substring([Math]::Max(0, $after[-1].Length - 40))))"

if ($script:failures -gt 0) { "check-code failed: $script:failures of $($script:passes + $script:failures) checks"; exit 1 }
"check-code passed: $script:passes checks"
