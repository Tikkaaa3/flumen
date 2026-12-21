# Proves exporting a Space as Markdown from its row menu: a seeded Pages
# Space and Canvas Space, each with text, checklists, a card, a code block, an
# image, and ink, are exported to a folder. The checks read the two .md files,
# every picture they link, the app's notices, and the replay's times. Each
# export waits for its notice before the next menu opens, since opening a
# row's menu clears the notice line. A launch of its own then exports the
# Canvas again and clicks Star in the row's menu while that export is still
# writing, so the app stayed responsive.
#   pwsh -File scripts/check-export.ps1
# It sends no input through Windows and never takes the foreground. The launch
# passes --no-activate and --no-companion and drives the window with --replay,
# whose export step answers the save picker with the target path, and
# --report-focus, whose notices and rows the checks read.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-export')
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

function Unquote([string]$s) { $s -replace '\\"', '"' -replace '\\\\', '\' }
function Save-Replay([string]$name, [object[]]$steps, [int]$gap = 10, [int]$quitAfter = 500) {
    $t = 0
    $timed = foreach ($s in $steps) { $s.at = $t; $t += $gap; $s }
    $timed = @($timed) + @{ at = $t - $gap + $quitAfter; quit = $true }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
    Save-NoteRows $path $timed
    $path
}
function Invoke-Flumen([string]$dir, [string]$replay) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    # The notes bar starts folded since M19a. These replays click its rows, so
    # each launch starts as someone who left it open, keeping the saved tabs.
    $barFile = Join-Path $dir 'tabs.json'
    & { New-Item -ItemType Directory -Force $dir | Out-Null
        $saved = if (Test-Path $barFile) { Get-Content -Raw $barFile | ConvertFrom-Json -AsHashtable } else { @{} }
        $saved['notes_bar'] = $true
        [IO.File]::WriteAllText($barFile, (ConvertTo-Json $saved -Depth 10 -Compress)) }
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--window-size', '1280x800', '--replay', $replay, '--report-focus')) { $psi.ArgumentList.Add($a) }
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
    $lines = @($stdout.Result -split "`r?`n" | Where-Object { $_ })
    Assert-NoteRows $replay $lines
    $lines
}
function Get-Dump([string]$dir) {
    $dump = & "$examples\dump.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    @($dump)
}
function Key([string]$key) { @{ key = $key } }
function Text([string]$text) { @{ text = $text } }
function Click([string]$probe, [int]$nth = 0) { @{ click = $probe; nth = $nth } }
function Wait([string]$probe, [int]$nth = 0) { @{ wait = $probe; nth = $nth } }
# Stars a note from its row's menu.
function Star([string]$title, [int]$nth) { (Note-Row click $title $nth @{ button = 'right' }), (Wait 'row-menu-star'), (Click 'row-menu-star') }
function Export-Step([string]$path) { @{ export = $path } }
function Read-Steps([string[]]$lines) {
    $steps = [Collections.Generic.List[object]]::new()
    foreach ($line in $lines) {
        if ($line -match '^replay step=(\d+) (\w+) unix-ms=(\d+)$') {
            $steps.Add([pscustomobject]@{ Index = [int]$Matches[1]; Kind = $Matches[2]; At = [long]$Matches[3] })
        }
    }
    $steps.ToArray()
}
function Read-Exports([string[]]$lines) {
    $exports = [Collections.Generic.List[object]]::new()
    foreach ($line in $lines) {
        if ($line -match '^export space="(.*)" path="(.*)" ok=(true|false) ms=(\d+) unix-ms=(\d+)$') {
            $exports.Add([pscustomobject]@{
                    Space = Unquote $Matches[1]; Path = Unquote $Matches[2]
                    Ok = $Matches[3] -eq 'true'; Ms = [int]$Matches[4]; At = [long]$Matches[5]
                })
        }
    }
    $exports.ToArray()
}
function Read-Lists([string[]]$lines) {
    $lists = [Collections.Generic.List[object]]::new()
    $current = $null
    foreach ($line in $lines) {
        if ($line -match '^spaces-list .* notice="(.*)" empty=.* focus=(\S+) unix-ms=(\d+)$') {
            $current = [pscustomobject]@{
                Notice = Unquote $Matches[1]; Focus =$Matches[2]; At = [long]$Matches[3]
                Rows = [Collections.Generic.List[object]]::new()
            }
            $lists.Add($current)
        } elseif ($null -ne $current -and $line -match '^spaces-row ix=(\d+) title="(.*)" kind=\w+ star=(true|false) tags=') {
            $current.Rows.Add([pscustomobject]@{
                    Index = [int]$Matches[1]; Title = Unquote $Matches[2]; Star = $Matches[3] -eq 'true'
                })
        }
    }
    $lists.ToArray()
}
function Links([string]$md) {
    @([regex]::Matches($md, '!\[\]\(<([^>]+)>\)') | ForEach-Object { $_.Groups[1].Value })
}
function Asset-Path([string]$mdPath, [string]$link) {
    Join-Path (Split-Path $mdPath -Parent) ($link -replace '/', '\')
}
function Is-Png([string]$path) {
    $bytes = [IO.File]::ReadAllBytes($path)
    $bytes.Length -ge 8 -and (($bytes[0..7] -join ',') -ceq '137,80,78,71,13,10,26,10')
}
Add-Type -AssemblyName System.Drawing
# A PNG's pixel size and how many sampled pixels left of column $belowX differ
# from its corner, which the exporter's padding leaves as background. $null if
# it won't decode.
function Read-Png([string]$path, [int]$belowX = [int]::MaxValue) {
    try { $bmp = [Drawing.Bitmap]::new($path) } catch { return $null }
    try {
        $bg = $bmp.GetPixel(0, 0).ToArgb()
        $step = [Math]::Max(1, [int][Math]::Ceiling([Math]::Sqrt($bmp.Width * $bmp.Height / 40000)))
        $ink = 0
        for ($y = 0; $y -lt $bmp.Height; $y += $step) {
            for ($x = 0; $x -lt [Math]::Min($bmp.Width, $belowX); $x += $step) {
                if ($bmp.GetPixel($x, $y).ToArgb() -ne $bg) { $ink++ }
            }
        }
        [pscustomobject]@{ Size = "$($bmp.Width)x$($bmp.Height)"; Ink = $ink }
    } finally { $bmp.Dispose() }
}
# Where the 12 points of seed.rs's `ellipse` reach on one axis: the last
# point repeats the first, so 11 angles.
function Ellipse-Span([double]$r, [string]$axis) {
    $v = 0..10 | ForEach-Object { $a = 2 * [Math]::PI * $_ / 11; $r * $(if ($axis -eq 'x') { [Math]::Cos($a) } else { [Math]::Sin($a) }) }
    $v | Measure-Object -Minimum -Maximum
}
# drawings.rs crops to the ink's reach, the points grown by half the medium
# width (3 units), pads 8 units each side, and draws 2 pixels per unit.
function Drawing-Px([double]$from, [double]$to) { [int][Math]::Ceiling(($to - $from + 3 + 16) * 2) }
function Ellipse-Px([double]$rx, [double]$ry) {
    $x = Ellipse-Span $rx 'x'; $y = Ellipse-Span $ry 'y'
    "$(Drawing-Px $x.Minimum $x.Maximum)x$(Drawing-Px $y.Minimum $y.Maximum)"
}
function Same-File([string]$a, [string]$b) {
    (Get-FileHash -Algorithm SHA256 $a).Hash -ceq (Get-FileHash -Algorithm SHA256 $b).Hash -and
    (Get-Item -LiteralPath $a).Length -eq (Get-Item -LiteralPath $b).Length
}

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $Data | Out-Null

$dir = Join-Path $Data 'space'
& "$examples\seed.exe" $dir --export | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed --export failed' }
$out = Join-Path $Data 'out'
New-Item -ItemType Directory -Force $out | Out-Null
$pagesMd = Join-Path $out 'Exported Pages.md'
$canvasMd = Join-Path $out 'Exported Canvas.md'
$blocked = Join-Path $Data 'missing'
[IO.File]::WriteAllText($blocked, 'not a folder')
$badMd = Join-Path $blocked 'Exported Pages.md'
$noExt = Join-Path $out 'Existing Plan'
$existingMd = "$noExt.md"
$existingFiles = "$noExt files"
$existingText = "keep this file`n"
[IO.File]::WriteAllText($existingMd, $existingText, $utf8)
$existingHash = (Get-FileHash -Algorithm SHA256 $existingMd).Hash
$before = Get-Dump $dir

$steps = @(
    (Note-Row wait 'Exported Canvas' 1)
    (Click 'row-more' 0)
    (Wait 'row-menu-export')
    (Export-Step $pagesMd)
    (Wait 'filter-notice')
    (Click 'notice-dismiss')
    (Star 'Exported Pages' 0)
    (Wait 'row-more' 1)
    (Click 'row-more' 1)
    (Wait 'row-menu-export')
    (Export-Step $canvasMd)
    (Wait 'filter-notice')
    (Click 'notice-dismiss')
    (Click 'row-more' 0)
    (Wait 'row-menu-export')
    (Export-Step $badMd)
    (Wait 'filter-notice')
    (Click 'notice-dismiss')
    (Click 'row-more' 0)
    (Wait 'row-menu-export')
    (Export-Step $noExt)
    (Wait 'filter-notice')
)
$run = Invoke-Flumen $dir (Save-Replay 'export' $steps)
$read = Read-Steps $run
$exports = Read-Exports $run
$lists = Read-Lists $run
"  Exports:"; $exports | ForEach-Object { "    $($_.Space): ok=$($_.Ok) ms=$($_.Ms) $($_.Path)" }
"  The list, change by change:"; $lists | ForEach-Object {
    $rows = @($_.Rows | ForEach-Object { "$($_.Title)$(if ($_.Star) { '*' })" }) -join ' | '
    "    rows=[$rows] notice=`"$($_.Notice)`""
}

Check ($read.Count -eq @($steps).Count + 1) "the export replay ran all its steps and quit ($($read.Count) step lines)"
Check ($exports.Count -eq 3) "each of the three Export actions finished on the background task ($($exports.Count))"
Check ($exports.Count -ge 2 -and $exports[0].Ok -and $exports[1].Ok -and $exports[0].Path -ceq $pagesMd -and $exports[1].Path -ceq $canvasMd) "the Pages and Canvas exports succeeded to the picked paths"
Check ($exports.Count -ge 3 -and -not $exports[2].Ok -and -not (Test-Path $badMd)) "an export whose folder is a file fails, and writes no file"


$pagesNotice = "Exported to $pagesMd"
$canvasNotice = "Exported to $canvasMd"
Check (@($lists | Where-Object { $_.Notice -ceq $pagesNotice }).Count -ge 1) "the list says where the Pages export went"
Check (@($lists | Where-Object { $_.Notice -ceq $canvasNotice }).Count -ge 1) "the list says where the Canvas export went"
Check (@($lists | Where-Object { $_.Notice -like "Couldn$([char]0x2019)t export*" }).Count -ge 1) "the list says the failed export couldn't run"
$refusal = 'Existing Plan.md already exists. Pick it in the dialog to replace it.'
Check (@($lists | Where-Object { $_.Notice -ceq $refusal }).Count -ge 1) "the list refuses a picked path whose .md it did not confirm ($refusal)"
Check ((Test-Path -LiteralPath $existingMd) -and ((Get-FileHash -Algorithm SHA256 $existingMd).Hash -ceq $existingHash) -and ([IO.File]::ReadAllText($existingMd, $utf8) -ceq $existingText)) 'the existing .md is byte-for-byte unchanged'
Check (-not (Test-Path -LiteralPath $existingFiles)) 'the refused export created no files folder beside it'
Check (@($exports | Where-Object { $_.Path -ceq "$noExt.md" }).Count -eq 0) 'no export ran for the path without an extension'
$starred = @($lists | Where-Object {
        @($_.Rows | Where-Object { $_.Title -ceq 'Exported Pages' -and $_.Star }).Count -eq 1
    })
Check ($starred.Count -ge 1) "Star in the Pages row's menu landed after its export"

$stored = @(Get-ChildItem (Join-Path $dir 'images') -File | Select-Object -First 1)
Check ($stored.Count -eq 1) "the seed stored one image ($($stored.Count))"
$hash = if ($stored.Count -eq 1) { $stored[0].Name } else { '' }
$imageName = "image-$($hash.Substring(0, [Math]::Min(12, $hash.Length))).png"
$storedPath = if ($stored.Count -eq 1) { $stored[0].FullName } else { '' }

$pages = if (Test-Path $pagesMd) { [IO.File]::ReadAllText($pagesMd) } else { '' }
$pagesLinks = @(Links $pages)
$pagesDrawings = @($pagesLinks | Where-Object { $_ -like '*drawing-*.png' })
$pagesImages = @($pagesLinks | Where-Object { $_ -like '*image-*.png' })
Check ($pages.Contains('The quick brown fox jumps over the lazy dog.') -and $pages.Contains('- [ ] Buy milk') -and $pages.Contains('- [x] Ship the build')) 'the Pages .md holds its text and both checklist states'
Check ($pages.Contains("**Q:** What is two plus two?`n**A:** Four")) "the Pages .md holds its card ($([regex]::Match($pages, '(?s)\*\*Q:.{0,80}').Value -replace "`n", '\n'))"
Check ($pages.Contains('```rust') -and $pages.Contains('println!("exported");')) 'the Pages .md holds its Rust code block'
Check ($pagesLinks.Count -eq 4 -and $pagesDrawings.Count -eq 3 -and $pagesImages.Count -eq 1) "the Pages .md links three drawings and one image ($($pagesLinks -join ', '))"
Check ($pagesDrawings.Count -eq 3 -and ($pagesDrawings -join ',') -ceq 'Exported Pages files/drawing-1.png,Exported Pages files/drawing-2.png,Exported Pages files/drawing-3.png') "the Pages drawings are named in order next to the file ($($pagesDrawings -join ', '))"
Check ($pagesImages.Count -eq 1 -and $pagesImages[0] -ceq "Exported Pages files/$imageName") "the Pages image is named by its hash next to the file ($($pagesImages -join ', '))"
$missing = @($pagesLinks | Where-Object { -not (Test-Path -LiteralPath (Asset-Path $pagesMd $_)) })
Check ($missing.Count -eq 0 -and $pagesLinks.Count -eq 4) "every file the Pages .md links exists beside it ($($missing -join ', '))"
Check (@($pagesDrawings | Where-Object { $p = Asset-Path $pagesMd $_; Is-Png $p }).Count -eq 3) 'each Pages drawing is a PNG'
# One ellipse per drawing, in block order: on the heading's margin, the
# paragraph's text, and the card's.
$pagesPx = @((Ellipse-Px 14 10), (Ellipse-Px 16 11), (Ellipse-Px 20 11))
$pagesPng = @($pagesDrawings | ForEach-Object { Read-Png (Asset-Path $pagesMd $_) })
Check ($pagesPng.Count -eq 3 -and (@($pagesPng | ForEach-Object Size) -join ',') -ceq ($pagesPx -join ',')) "each Pages drawing decodes at its ink's size, 2 pixels per unit ($(@($pagesPng | ForEach-Object Size) -join ', '), expected $($pagesPx -join ', '))"
Check ($pagesPng.Count -eq 3 -and @($pagesPng | Where-Object { $_.Ink -gt 0 }).Count -eq 3) "each Pages drawing shows ink on its background ($(@($pagesPng | ForEach-Object Ink) -join ', ') sampled ink pixels)"
Check ($pagesImages.Count -eq 1 -and $stored.Count -eq 1 -and (Same-File (Asset-Path $pagesMd $pagesImages[0]) $storedPath)) 'the Pages image is a byte-for-byte copy of the stored image'

$canvas = if (Test-Path $canvasMd) { [IO.File]::ReadAllText($canvasMd) } else { '' }
$canvasLinks = @(Links $canvas)
$canvasDrawings = @($canvasLinks | Where-Object { $_ -like '*drawing-*.png' })
$canvasImages = @($canvasLinks | Where-Object { $_ -like '*image-*.png' })
Check ($canvas.Contains('Canvas notes for export') -and $canvas.Contains('- [ ] Canvas checklist')) 'the Canvas .md holds its text and checklist'
Check ($canvas.Contains("**Q:** What is a canvas?`n**A:** A board of boxes.")) 'the Canvas .md holds its card'
Check ($canvas.Contains('```rust') -and $canvas.Contains('let x = 1;')) 'the Canvas .md holds its Rust code block'
Check ($canvasLinks.Count -eq 2 -and $canvasDrawings.Count -eq 1 -and $canvasImages.Count -eq 1) "the Canvas .md links one drawing and one image ($($canvasLinks -join ', '))"
Check ($canvasDrawings.Count -eq 1 -and $canvasDrawings[0] -ceq 'Exported Canvas files/drawing-1.png') "the Canvas drawing is named next to the file ($($canvasDrawings -join ', '))"
Check ($canvasImages.Count -eq 1 -and $canvasImages[0] -ceq "Exported Canvas files/$imageName") "the Canvas image is named by its hash next to the file ($($canvasImages -join ', '))"
$missing = @($canvasLinks | Where-Object { -not (Test-Path -LiteralPath (Asset-Path $canvasMd $_)) })
Check ($missing.Count -eq 0 -and $canvasLinks.Count -eq 2) "every file the Canvas .md links exists beside it ($($missing -join ', '))"
Check ($canvasDrawings.Count -eq 1 -and (Is-Png (Asset-Path $canvasMd $canvasDrawings[0]))) 'the Canvas drawing, ink over its image, is a PNG'
# The 40 by 100 grid of small ellipses from (20, 20), 18 by 8 apart, sets
# the left, top, and bottom; the 320-wide image box at x 560 sets the right,
# with no stroke reach past its edge. Left of the image only strokes draw, so
# ink counted there is a stroke and not the image.
$x = Ellipse-Span 7 'x'; $y = Ellipse-Span 3.5 'y'
$imagePx = [int][Math]::Floor((560 - (20 + $x.Minimum - 1.5 - 8)) * 2)
$canvasPx = "$(Drawing-Px (20 + $x.Minimum) (560 + 320 - 1.5))x$(Drawing-Px (20 + $y.Minimum) (20 + 8 * 99 + $y.Maximum))"
$canvasPng = if ($canvasDrawings.Count -eq 1) { Read-Png (Asset-Path $canvasMd $canvasDrawings[0]) $imagePx }
Check ($canvasPng -and $canvasPng.Size -ceq $canvasPx) "the Canvas drawing decodes at the size of its ink and image, 2 pixels per unit ($($canvasPng.Size), expected $canvasPx)"
Check ($canvasPng -and $canvasPng.Ink -gt 0) "the Canvas drawing shows stroke ink left of its image, before px $imagePx ($($canvasPng.Ink) sampled ink pixels)"
Check ($canvasImages.Count -eq 1 -and $stored.Count -eq 1 -and (Same-File (Asset-Path $canvasMd $canvasImages[0]) $storedPath)) 'the Canvas image is a byte-for-byte copy of the stored image'

# Star while an export runs, in a launch of its own: the Canvas is exported
# again and the row's menu opens at once. Its notice is waited for after the
# click; the menu's opening clears a notice already shown, so a wait that
# times out means the export finished before the menu opened, and the click
# could not have landed during it.
$concurrentMd = Join-Path $out 'Exported Canvas again.md'
$steps = @(
    (Note-Row wait 'Exported Canvas' 1)
    (Click 'row-more' 1)
    (Wait 'row-menu-export')
    (Export-Step $concurrentMd)
    (Star 'Exported Canvas' 1)
    (Wait 'filter-notice')
)
$concurrentIx = 3
$run = $null
try {
    $run = Invoke-Flumen $dir (Save-Replay 'export-star' $steps)
} catch {
    Check $false "the export-and-star replay ran to its end ($($_.Exception.Message))"
}
if ($run) {
    $read = Read-Steps $run
    $exports = Read-Exports $run
    $lists = Read-Lists $run
    Check ($read.Count -eq @($steps).Count + 1) "the export-and-star replay ran all its steps and quit ($($read.Count) step lines)"
    $again = @($exports | Where-Object { $_.Path -ceq $concurrentMd })
    $click = if ($read.Count -gt $concurrentIx + 3) { $read[$concurrentIx + 3] }
    if ($again.Count -eq 1 -and $again[0].Ok -and $click) {
        $start = $read[$concurrentIx].At
        $offsets = @($read[($concurrentIx + 1)..($concurrentIx + 3)] | ForEach-Object { "$($_.Kind) +$($_.At - $start)" }) -join ', '
        Check ($click.Kind -eq 'click' -and $start -le $click.At -and $click.At -lt $again[0].At) "the star click ran between the Canvas export's step and its finish, so the app stayed responsive ($($click.At - $start) ms into a $($again[0].Ms) ms export, finished at +$($again[0].At - $start); $offsets ms)"
    } else {
        Check $false "the second Canvas export finished to its path and the star click ran ($($again.Count) exports)"
    }
    Check (@($lists | Where-Object { $_.Notice -ceq "Exported to $concurrentMd" }).Count -ge 1) 'the list says where the export beside the star went'
    $starredCanvas = @($lists | Where-Object { @($_.Rows | Where-Object { $_.Title -ceq 'Exported Canvas' -and $_.Star }).Count -eq 1 })
    Check ($starredCanvas.Count -ge 1) "Star in the Canvas row's menu landed while its export ran"
    $concurrent = if (Test-Path -LiteralPath $concurrentMd) { [IO.File]::ReadAllText($concurrentMd) } else { '' }
    $concurrentLinks = @(Links $concurrent)
    $want = $canvas.Replace('Exported Canvas files/', 'Exported Canvas again files/')
    Check ($canvas -and $concurrent -ceq $want) 'the export beside the star wrote the same Canvas .md, its links in its own files folder'
    $same = @(for ($i = 0; $i -lt $canvasLinks.Count; $i++) {
            if ($i -lt $concurrentLinks.Count -and (Test-Path -LiteralPath (Asset-Path $concurrentMd $concurrentLinks[$i])) -and
                (Same-File (Asset-Path $canvasMd $canvasLinks[$i]) (Asset-Path $concurrentMd $concurrentLinks[$i]))) { $i }
        })
    Check ($concurrentLinks.Count -eq $canvasLinks.Count -and $same.Count -eq $canvasLinks.Count -and $canvasLinks.Count -eq 2) "every file it links is a byte-for-byte copy of the first Canvas export's ($($same.Count) of $($canvasLinks.Count))"
}

$after = Get-Dump $dir
Check (($before -join "`n") -ceq ($after -join "`n")) "exporting wrote nothing in the data folder ($($before.Count) and $($after.Count) dump lines)"

# Re-exports, a failed export over an earlier one, the export notice across
# pages, and a save dialog that fails to open. Kept apart from the checks
# above, on their own seeded folder.
function Files-State([string]$folder) {
    @(Get-ChildItem -LiteralPath $folder -File -ErrorAction SilentlyContinue | Sort-Object Name |
            ForEach-Object { "$($_.Name)=$((Get-FileHash -Algorithm SHA256 -LiteralPath $_.FullName).Hash)" }) -join ','
}
$tidyDir = Join-Path $Data 'tidy'
& "$examples\seed.exe" $tidyDir --export | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'seed --export failed' }
$tidyOut = Join-Path $Data 'tidy-out'
$againMd = Join-Path $tidyOut 'Again.md'
$againFiles = Join-Path $tidyOut 'Again files'
$keptMd = Join-Path $tidyOut 'Kept.md'
$keptFiles = Join-Path $tidyOut 'Kept files'
New-Item -ItemType Directory -Force $againFiles | Out-Null
[IO.File]::WriteAllText((Join-Path $againFiles 'notes.txt'), "my notes`n", $utf8)
[IO.File]::WriteAllText((Join-Path $againFiles 'drawing-final.png'), 'my own picture', $utf8)
[IO.File]::WriteAllText((Join-Path $againFiles 'drawing-7.png'), 'from an earlier export', $utf8)
$dialogError = 'no save dialog for the test'
$steps = @(
    (Note-Row wait 'Exported Canvas' 1)
    (Click 'row-more' 0)
    (Wait 'row-menu-export')
    (Export-Step $againMd)
    (Wait 'filter-notice')
    (Click 'notice-dismiss')
    (Click 'row-more' 1)
    (Wait 'row-menu-export')
    (Export-Step $againMd)
    (Wait 'filter-notice')
    (Click 'notice-dismiss')
    (Click 'row-more' 0)
    (Wait 'row-menu-export')
    (Export-Step $keptMd)
    (Wait 'filter-notice')
    (Key 'ctrl-4')
    (Wait 'tasks-add')
    (Key 'ctrl-2')
    (Wait 'filter-notice')
    (Key 'tab')
    (Click 'notice-dismiss')
    (Note-Row wait 'Exported Canvas' 1)
    (Click 'row-more' 0)
    (Wait 'row-menu-export')
    @{ export = @{ fails = $dialogError } }
    (Wait 'filter-notice')
)
$run = Invoke-Flumen $tidyDir (Save-Replay 'tidy' $steps)
$read = Read-Steps $run
$exports = Read-Exports $run
$lists = Read-Lists $run
Check ($read.Count -eq @($steps).Count + 1) "the re-export replay ran all its steps and quit ($($read.Count) step lines)"
Check ($exports.Count -eq 3 -and @($exports | Where-Object { $_.Ok }).Count -eq 3) "the Pages, Canvas, and Pages exports succeeded ($(@($exports | ForEach-Object { "$($_.Space) ok=$($_.Ok)" }) -join ', '))"

$again = if (Test-Path -LiteralPath $againMd) { [IO.File]::ReadAllText($againMd) } else { '' }
$againLinks = @(Links $again)
$againNames = @(Get-ChildItem -LiteralPath $againFiles -File -ErrorAction SilentlyContinue | Sort-Object Name | ForEach-Object Name)
Check ($again.Contains('Canvas notes for export') -and -not $again.Contains('The quick brown fox')) 'the re-export replaced the .md with the Canvas Space'
Check ($againLinks.Count -eq 2 -and ($againLinks | Where-Object { -not (Test-Path -LiteralPath (Asset-Path $againMd $_)) }).Count -eq 0) "every file the re-exported .md links exists ($($againLinks -join ', '))"
Check (($againNames -join ',') -ceq "drawing-1.png,drawing-final.png,$imageName,notes.txt") "the re-export removed the drawings it no longer links and kept files it never wrote ($($againNames -join ', '))"
Check ([IO.File]::ReadAllText((Join-Path $againFiles 'notes.txt'), $utf8) -ceq "my notes`n" -and [IO.File]::ReadAllText((Join-Path $againFiles 'drawing-final.png'), $utf8) -ceq 'my own picture') 'the files the export never wrote are unchanged'

$keptNotice = "Exported to $keptMd"
$leftIx = @(0..($steps.Count - 1) | Where-Object { $steps[$_].key -eq 'ctrl-4' })
$dismissIx = @(0..($steps.Count - 1) | Where-Object { $steps[$_].click -eq 'notice-dismiss' -and $_ -gt $leftIx[0] })
if ($leftIx.Count -eq 1 -and $dismissIx.Count -eq 1 -and $read.Count -gt $dismissIx[0]) {
    $left = $read[$leftIx[0]].At
    $dismissed = $read[$dismissIx[0]].At
    $beforeLeft = @($lists | Where-Object { $_.At -lt $left })
    $away = @($lists | Where-Object { $_.At -ge $left -and $_.At -lt $dismissed })
    $afterDismiss = @($lists | Where-Object { $_.At -ge $dismissed })
    Check ($beforeLeft.Count -ge 1 -and $beforeLeft[-1].Notice -ceq $keptNotice -and @($away | Where-Object { $_.Notice -cne $keptNotice }).Count -eq 0) "the export notice stayed while Tasks showed, the notes bar still beside it, and after the notes came back ($($away.Count) list changes between)"
    Check ($afterDismiss.Count -ge 1 -and $afterDismiss[0].Notice -ceq '') 'the notice went once it was dismissed'
} else {
    Check $false 'the leave, return, and dismiss steps ran'
    Check $false 'the notice went once it was dismissed'
}
Check (@($lists | Where-Object { $_.Notice -ceq "Couldn$([char]0x2019)t open the save dialog: $dialogError" }).Count -ge 1) 'a save dialog that fails to open says so on the export line'
Check ($exports.Count -eq 3) 'the failed dialog started no export'

$keptMdHash = if (Test-Path -LiteralPath $keptMd) { (Get-FileHash -Algorithm SHA256 -LiteralPath $keptMd).Hash } else { '' }
$keptState = Files-State $keptFiles
Get-ChildItem (Join-Path $tidyDir 'images') -File | Remove-Item
$steps = @(
    (Note-Row wait 'Exported Canvas' 1)
    (Click 'row-more' 0)
    (Wait 'row-menu-export')
    (Export-Step $keptMd)
    (Wait 'filter-notice')
)
$run = Invoke-Flumen $tidyDir (Save-Replay 'tidy-fail' $steps)
$exports = Read-Exports $run
Check ($exports.Count -eq 1 -and -not $exports[0].Ok) 'an export over an earlier one fails when its image file is gone'
Check ($keptMdHash -and (Get-FileHash -Algorithm SHA256 -LiteralPath $keptMd).Hash -ceq $keptMdHash -and (Files-State $keptFiles) -ceq $keptState -and $keptState) 'the failed export left the earlier .md and its files byte for byte unchanged'
$leftover = @(Get-ChildItem -LiteralPath $tidyOut -Force | Where-Object { $_.Name -like '*.export-tmp*' } | ForEach-Object Name)
Check ($leftover.Count -eq 0) "the failed export left no temporary file behind ($($leftover -join ', '))"

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
if ($script:failures -gt 0) { "check-export failed: $($script:failures) of $($script:passes + $script:failures) checks"; exit 1 }
"check-export passed: $($script:passes) checks"
