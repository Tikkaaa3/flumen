# The images gate. It runs the intake checks below, then each section in
# scripts\images\ in name order, and sums their PASS and FAIL lines.
#   pwsh -File scripts/check-images.ps1 [-Only <name>]
# -Only runs the parts whose name contains it: intake, canvas, or pages.
#
# Nothing here sends input through Windows or takes the foreground: every
# launch passes --no-activate and --no-companion and drives the window with
# --replay, whose paste, drop and pick steps never touch the real clipboard
# or open a real dialog. Each section runs as its own pwsh process on a
# folder under -Data, after this script has built the binaries once.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-images'),
    [string]$Only
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Set-Location (Split-Path $PSScriptRoot -Parent)

$sections = @(Get-ChildItem (Join-Path $PSScriptRoot 'images') -Filter '*.ps1' | Sort-Object Name | Where-Object { -not $Only -or $_.BaseName -like "*$Only*" })
$intake = -not $Only -or 'intake' -like "*$Only*"
if (-not $intake -and -not $sections) { throw "no part named $Only" }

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

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null

function Hash([string]$path) { (Get-FileHash -Algorithm SHA256 $path).Hash.ToLowerInvariant() }
function Short([string]$path) { (Hash $path).Substring(0, 12) }

function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 150, [int]$quitAfter = 600) {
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

function Invoke-Flumen([string]$replay, [string[]]$Extra = @()) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    # The notes bar starts folded since M19a. These replays click its rows, so
    # each launch starts as someone who left it open, keeping the saved tabs.
    $barFile = Join-Path $dir 'tabs.json'
    & { New-Item -ItemType Directory -Force $dir | Out-Null
        $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
        $saved['notes_bar'] = $true
        [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--window-size', '1280x800', '--replay', $replay) + $Extra) { $psi.ArgumentList.Add($a) }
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
    @($stdout.Result -split "`r?`n" | Where-Object { $_ })
}

function Get-Dump {
    $dump = & "$examples\dump.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    @($dump)
}
function Space-Lines($dump, [string]$title) {
    $in = $false
    foreach ($line in $dump) {
        if ($line -like 'space *') { $in = $line -like "space `"$title`"*"; continue }
        if ($in -and $line -match '^\s*(p|image|box) ') { $line.Trim() }
    }
}
function Intakes($lines) {
    @($lines | Where-Object { $_ -cmatch '^image-intake ' } | ForEach-Object {
            if ($_ -cmatch '^image-intake added=(\d+) landed=(true|false) hashes=(\S+) skipped=(\d+) strip="(.*)"$') {
                [pscustomobject]@{ Added = [int]$Matches[1]; Landed = $Matches[2] -eq 'true'; Hashes = @($Matches[3] -split ',' | Where-Object { $_ -ne '-' }); Skipped = [int]$Matches[4]; Strip = $Matches[5] }
            }
        })
}
function Ran($lines, $steps) { @($lines | Where-Object { $_ -like 'replay step=*' }).Count -eq @($steps | Where-Object { -not $_.Contains('pause') }).Count + 1 }
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Pause([int]$ms) { @{ pause = $ms } }
function Wait([string]$probe) { @{ wait = $probe; nth = 0 } }
function Click([string]$probe) { @{ click = $probe; nth = 0; clicks = 1 } }
function Near([double]$a, [double]$b) { [Math]::Abs($a - $b) -lt 0.05 }
function At($view, [double]$x, [double]$y) { @(($view[0] + $x / $view[2]), ($view[1] + $y / $view[2])) }

if ($intake) {
    '== intake'
    $files = Join-Path $Data 'files'
    $dir = Join-Path $Data 'space'
    $store = Join-Path $dir 'images'
    $made = @(& "$examples\seed.exe" $dir --image-files $files)
    if ($LASTEXITCODE -ne 0) { throw 'seed --image-files failed' }
    $png = Join-Path $files 'shot.png'
    $bmp = Join-Path $files 'bitmap.bmp'
    $jpg = Join-Path $files 'photo.jpg'
    $gif = Join-Path $files 'anim.gif'
    $tall = Join-Path $files 'tall.png'
    $twice = Join-Path $files 'pic.webp'
    $notes = Join-Path $files 'notes.txt'
    $listed = @($made | Where-Object { $_ -match "^(.+)`t([0-9a-f]{64})$" -and (Hash $Matches[1]) -ceq $Matches[2] })
    Check ($listed.Count -eq 6 -and (Test-Path $notes)) "seed --image-files writes six images, each listed with its SHA-256, and a text file ($($listed.Count) of $($made.Count) lines match)"

    $pages = @(
        Click 'notes-new'; Wait 'new-pages'; Click 'new-pages'; Wait 'note-name'
        Key 'f2'; Text 'Shots'; Pause 300; Key 'enter'; Pause 300
        Text 'hello world'; foreach ($i in 1..6) { Key 'left' }
        @{ paste = @{ image = $png } }
        @{ paste = @{ bitmap = $bmp } }
        @{ paste = @{ files = @($jpg, $gif) } }
        @{ drop = @($gif, $jpg); over = @{ block = 5; offset = 6; dx = 0; dy = 4 } }
        @{ pick = @($tall) }
        @{ paste = @{ files = @($notes) } }
        @{ paste = @{ files = @($twice, $twice) } }
        Key 'ctrl-z'; Pause 1500
    )
    $run = Invoke-Flumen (Save-Replay 'pages' $pages) @('--report-pages')
    Check (Ran $run $pages) "the Pages replay ran all its steps and quit ($(@($run | Where-Object { $_ -like 'replay step=*' }).Count) step lines)"
    $intakes = @(Intakes $run)
    Check ($intakes.Count -eq 7 -and @($intakes | Where-Object { -not $_.Landed }).Count -eq 0) "each paste, drop, and pick finished one add that landed ($($intakes.Count) adds)"

    $bmpHash = if ($intakes.Count -ge 2) { $intakes[1].Hashes[0] } else { '' }
    $bmpStored = Join-Path $store $bmpHash
    $magic = if ($bmpHash -and (Test-Path $bmpStored)) { [IO.File]::ReadAllBytes($bmpStored)[0..7] } else { @() }
    Check ($bmpHash -and (($magic -join ',') -ceq '137,80,78,71,13,10,26,10') -and (Hash $bmpStored) -ceq $bmpHash) "a pasted bitmap is stored as PNG, named by its SHA-256 ($bmpHash)"
    $wantHashes = @((Hash $png), $bmpHash, (Hash $jpg), (Hash $gif), (Hash $gif), (Hash $jpg), (Hash $tall))
    $gotHashes = @($intakes | Select-Object -First 5 | ForEach-Object { $_.Hashes })
    Check (($gotHashes -join ',') -ceq ($wantHashes -join ',')) "the PNG pasted as an image, the JPEG and GIF pasted as files and dropped, and the picked PNG are stored under their sources' SHA-256 in order"
    $identical = @($png, $jpg, $gif, $tall, $twice | Where-Object {
            $stored = Join-Path $store (Hash $_)
            (Test-Path $stored) -and ((Get-FileHash $stored).Hash -ceq (Get-FileHash $_).Hash) -and ((Get-Item $stored).Length -eq (Get-Item $_).Length)
        })
    Check ($identical.Count -eq 5) "every file pasted, dropped, or picked is stored byte for byte ($($identical.Count) of 5)"
    $named = @(Get-ChildItem $store -File | Where-Object { (Hash $_.FullName) -cne $_.Name })
    $parts = @(Get-ChildItem $store -File -Filter '*.part')
    Check ($named.Count -eq 0 -and $parts.Count -eq 0) "every stored file is named by its SHA-256 and no .part is left ($(@(Get-ChildItem $store -File).Count) files)"

    $skip = if ($intakes.Count -ge 6) { $intakes[5] } else { $null }
    Check ($skip -and $skip.Added -eq 0 -and $skip.Skipped -eq 1 -and $skip.Strip -ceq 'Not an image: notes.txt') "a file that is not an image is skipped and the foot says `"Not an image: notes.txt`" ($($skip.Strip))"
    $two = if ($intakes.Count -ge 7) { $intakes[6] } else { $null }
    $twiceFiles = @(Get-ChildItem $store -File | Where-Object Name -ceq (Hash $twice))
    Check ($two -and $two.Added -eq 2 -and ($two.Hashes -join ',') -ceq "$(Hash $twice),$(Hash $twice)" -and $twiceFiles.Count -eq 1) "the same file twice adds two images and stores one file ($($twiceFiles.Count) stored)"

    $expected = @(
        'p [] "hello"'
        "image $(Short $png) 1920x1080 own=642 [] `"`""
        "image $($bmpHash.Substring(0, [Math]::Min(12, $bmpHash.Length))) 640x480 own=640 [] `"`""
        "image $(Short $jpg) 4000x3000 own=642 [] `"`""
        "image $(Short $gif) 320x240 own=320 [] `"`""
        'p [] " world"'
        "image $(Short $gif) 320x240 own=320 [] `"`""
        "image $(Short $jpg) 4000x3000 own=642 [] `"`""
        "image $(Short $tall) 300x1200 own=229 [] `"`""
        'p [] ""'
    )
    $dump = Get-Dump
    $lines = @(Space-Lines $dump 'Shots')
    Check (($lines -join "`n") -ceq ($expected -join "`n")) "a paste splits the line it lands in, each add lands at the caret, a drop lands at the drop point, widths fit the 642 by 917 text area of a named note, and undo took the last add back ($($lines.Count) blocks)"
    if (($lines -join "`n") -cne ($expected -join "`n")) { Compare-Object $expected $lines -SyncWindow 0 | ForEach-Object { "  $($_.SideIndicator) $($_.InputObject)" } }

    $pieces = @($run | Where-Object { $_ -cmatch '^image-piece ' })
    $lastSnapshot = ($run | Where-Object { $_ -cmatch '^images snapshot=' } | Select-Object -Last 1)
    $lastPieces = if ($lastSnapshot -cmatch 'pieces=(\d+)') { @($pieces | Select-Object -Last ([int]$Matches[1])) } else { @() }
    Check ($lastPieces.Count -eq 7 -and @($lastPieces | Where-Object { $_ -cmatch 'paint=ready$' }).Count -ge 1 -and @($lastPieces | Where-Object { $_ -cmatch 'paint=(missing|undecodable)$' }).Count -eq 0) "the images on Pages paint from their stored files, none missing ($(@($lastPieces | Where-Object { $_ -cmatch 'paint=ready$' }).Count) of $($lastPieces.Count) ready, the rest out of view)"

    $board = @(
        Click 'notes-new'; Wait 'new-canvas'; Click 'new-canvas'; Wait 'note-name'
        Key 'f2'; Text 'Board'; Pause 300; Key 'enter'; Pause 300
        @{ paste = @{ image = $png } }
        @{ drop = @($gif); over = @{ x = 900; y = 120 } }
        @{ down = @{ x = 40; y = 60 } }; @{ up = @{ x = 40; y = 60 } }
        @{ paste = @{ files = @($jpg, $tall) } }
        Pause 600
    )
    $canvas = Invoke-Flumen (Save-Replay 'canvas' $board) @('--report-canvas')
    Check (Ran $canvas $board) "the canvas replay ran all its steps and quit ($(@($canvas | Where-Object { $_ -like 'replay step=*' }).Count) step lines)"
    $canvasIntakes = @(Intakes $canvas)
    Check ($canvasIntakes.Count -eq 3 -and @($canvasIntakes | Where-Object { -not $_.Landed }).Count -eq 0) "each canvas paste and drop finished one add that landed ($($canvasIntakes.Count) adds)"

    # Each box with the view of the snapshot before the one it first shows in,
    # which is the view its add started from.
    $views = [Collections.Generic.List[object]]::new()
    $boxes = [ordered]@{}
    foreach ($line in $canvas) {
        if ($line -cmatch '^canvas snapshot=\d+ view=(-?[\d.]+),(-?[\d.]+) zoom=([\d.]+) size=([\d.]+),([\d.]+) ') {
            $views.Add([double[]]@([double]$Matches[1], [double]$Matches[2], [double]$Matches[3], [double]$Matches[4], [double]$Matches[5]))
        } elseif ($line -cmatch '^canvas-box seq=(\d+) id=\S+ origin=(-?[\d.]+),(-?[\d.]+) width=([\d.]+) height=([\d.]+) ') {
            if (-not $boxes.Contains($Matches[1])) {
                $before = $views[[Math]::Max(0, $views.Count - 2)]
                $boxes[$Matches[1]] = [pscustomobject]@{ X = [double]$Matches[2]; Y = [double]$Matches[3]; W = [double]$Matches[4]; H = [double]$Matches[5]; View = $before }
            }
        }
    }
    $b = @($boxes.Values)
    $centre = if ($b.Count -ge 1) { At $b[0].View ($b[0].View[3] / 2) ($b[0].View[4] / 2) } else { @(0, 0) }
    Check ($b.Count -eq 4 -and (Near $b[0].W 640) -and (Near $b[0].H 360) -and (Near $b[0].X ($centre[0] - 320)) -and (Near $b[0].Y ($centre[1] - 180))) "a paste with no click centres the image in the view, 1920 pixels shown 640 wide ($(if ($b.Count) { "$($b[0].X),$($b[0].Y) w=$($b[0].W)" }))"
    $drop = if ($b.Count -ge 2) { At $b[1].View 900 120 } else { @(0, 0) }
    Check ($b.Count -ge 2 -and (Near $b[1].W 320) -and (Near $b[1].X ($drop[0] - 160)) -and (Near $b[1].Y ($drop[1] - 120))) "a drop centres the image on the drop point at its natural width ($(if ($b.Count -ge 2) { "$($b[1].X),$($b[1].Y) w=$($b[1].W)" }))"
    $click = if ($b.Count -ge 3) { At $b[2].View 40 60 } else { @(0, 0) }
    Check ($b.Count -ge 4 -and (Near $b[2].W 640) -and (Near $b[2].H 480) -and (Near $b[2].X $click[0]) -and (Near $b[2].Y $click[1]) -and (Near $b[3].W 300) -and (Near $b[3].H 1200) -and (Near $b[3].X $b[2].X) -and (Near $b[3].Y ($b[2].Y + 480 + 24))) "a paste after a click puts the first image's top-left there, the next 24 units below, each at most 640 wide ($(if ($b.Count -ge 4) { "$($b[2].X),$($b[2].Y) w=$($b[2].W); $($b[3].X),$($b[3].Y) w=$($b[3].W) h=$($b[3].H)" }))"
    $boardLines = @(Space-Lines (Get-Dump) 'Board')
    $boardImages = @($boardLines | Where-Object { $_ -like 'image *' })
    Check ($boardImages.Count -eq 4 -and @($boardImages | Where-Object { $_ -notlike '* box `[`] ""' }).Count -eq 0) "each canvas image is a box holding one image block that fits it ($($boardLines -join ' | '))"

    $before = Get-Dump
    $quiet = @(Pause 1500)
    $again = Invoke-Flumen (Save-Replay 'restart' $quiet) @('--report-canvas')
    $after = Get-Dump
    Check (($before -join "`n") -ceq ($after -join "`n")) "a restart shows the same dump ($($after.Count) lines)"
    $readyAgain = @($again | Where-Object { $_ -cmatch '^canvas-image .* paint=ready$' } | Select-Object -Last 4)
    Check ($readyAgain.Count -eq 4 -and @($again | Where-Object { $_ -cmatch '^canvas-image .* paint=(missing|undecodable)$' }).Count -eq 0) "after the restart, which reopens on the canvas, its four images paint from their stored files ($($readyAgain.Count) ready)"
    $db = & "$examples\check_db.exe" $dir
    Check ($db -eq 'integrity=ok foreign-key-problems=0 task-problems=0') "the database is clean and no image's file is missing ($db)"
}

$pwsh = (Get-Process -Id $PID).Path
foreach ($section in $sections) {
    "== $($section.BaseName)"
    $counted = $script:failures
    & $pwsh -NoProfile -File $section.FullName -Exe $Exe -Data (Join-Path $Data $section.BaseName) -NoBuild 2>&1 | ForEach-Object {
        $line = "$_"
        if ($line -like 'PASS *') { $script:passes++ } elseif ($line -like 'FAIL *') { $script:failures++ }
        $line
    }
    # A section that throws prints no FAIL line, only its exit code.
    if ($LASTEXITCODE -ne 0 -and $script:failures -eq $counted) { Check $false "$($section.BaseName) exited $LASTEXITCODE" }
}

if ($script:failures -gt 0) { "check-images failed: $script:failures of $($script:passes + $script:failures) checks (data kept in $Data)"; exit 1 }
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
"check-images passed: $script:passes checks"
