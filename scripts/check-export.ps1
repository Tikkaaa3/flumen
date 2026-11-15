# Proves exporting a Space as Markdown from its row menu: a seeded Pages
# Space and Canvas Space, each with text, checklists, a card, a code block, an
# image, and ink, are exported to a folder. The checks read the two .md files,
# every picture they link, the app's notices, and the replay's times: a click
# on the row's star runs while the canvas export is still writing, so the app
# stayed responsive.
#   pwsh -File scripts/check-export.ps1
# It sends no input through Windows and never takes the foreground. The launch
# passes --no-activate and --no-companion and drives the window with --replay,
# whose export step answers the save picker with the target path, and
# --report-focus, whose notices and rows the checks read.
param(
    [string]$Exe = 'target\release\focus.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'focus-check-export')
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
Set-Location (Split-Path $PSScriptRoot -Parent)

cargo build --release -q -p focus -p focus-store --bins --examples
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
    $path
}
function Invoke-Focus([string]$dir, [string]$replay) {
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in @('--no-companion', '--data-dir', $dir, '--no-activate', '--window-size', '1280x800', '--replay', $replay, '--report-focus')) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.UseShellExecute = $false
    $p = [Diagnostics.Process]::Start($psi)
    $stdout = $p.StandardOutput.ReadToEndAsync()
    $stderr = $p.StandardError.ReadToEndAsync()
    try {
        if (-not $p.WaitForExit(120000)) { throw "focus did not quit after $replay" }
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
    if ($p.ExitCode -ne 0 -or $stderr.Result.Trim()) { throw "focus exited $($p.ExitCode) after ${replay}: $($stderr.Result)" }
    @($stdout.Result -split "`r?`n" | Where-Object { $_ })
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
                Notice = Unquote $Matches[1]; Focus = $Matches[2]; At = [long]$Matches[3]
                Rows = [Collections.Generic.List[object]]::new()
            }
            $lists.Add($current)
        } elseif ($null -ne $current -and $line -match '^spaces-row ix=(\d+) title="(.*)" star=(true|false) tags=') {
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
    (Key 'ctrl-2')
    (Wait 'space-row' 1)
    (Click 'row-more' 0)
    (Wait 'row-menu-export')
    (Export-Step $pagesMd)
    (Click 'row-star' 0)
    (Wait 'filter-notice')
    (Click 'row-more' 1)
    (Wait 'row-menu-export')
    (Export-Step $canvasMd)
    (Click 'row-star' 1)
    (Wait 'filter-notice')
    (Click 'row-more' 0)
    (Wait 'row-menu-export')
    (Export-Step $badMd)
    (Wait 'filter-notice')
    (Click 'row-more' 0)
    (Wait 'row-menu-export')
    (Export-Step $noExt)
    (Wait 'filter-notice')
)
$run = Invoke-Focus $dir (Save-Replay 'export' $steps)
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

$exportIx = @(0..($steps.Count - 1) | Where-Object { $steps[$_].ContainsKey('export') })
if ($exportIx.Count -eq 4) {
    $canvasIx = $exportIx[1]
    $start = $read[$canvasIx].At
    $next = $read[$canvasIx + 1]
    $canvas = $exports[1]
    Check ($next.Kind -eq 'click' -and $start -le $next.At -and $next.At -lt $canvas.At) "the star click ran between the Canvas export's step and its finish, so the app stayed responsive ($($next.At - $start) ms into a $($canvas.Ms) ms export)"
} else {
    Check $false 'the export steps are in the replay'
}

$pagesNotice = "Exported to $pagesMd"
$canvasNotice = "Exported to $canvasMd"
Check (@($lists | Where-Object { $_.Notice -ceq $pagesNotice }).Count -ge 1) "the list says where the Pages export went"
Check (@($lists | Where-Object { $_.Notice -ceq $canvasNotice }).Count -ge 1) "the list says where the Canvas export went"
Check (@($lists | Where-Object { $_.Notice -like "Couldn't export*" }).Count -ge 1) "the list says the failed export couldn't run"
$refusal = 'Existing Plan.md already exists, pick it in the dialog to replace it'
Check (@($lists | Where-Object { $_.Notice -ceq $refusal }).Count -ge 1) "the list refuses a picked path whose .md it did not confirm ($refusal)"
Check ((Test-Path -LiteralPath $existingMd) -and ((Get-FileHash -Algorithm SHA256 $existingMd).Hash -ceq $existingHash) -and ([IO.File]::ReadAllText($existingMd, $utf8) -ceq $existingText)) 'the existing .md is byte-for-byte unchanged'
Check (-not (Test-Path -LiteralPath $existingFiles)) 'the refused export created no files folder beside it'
Check (@($exports | Where-Object { $_.Path -ceq "$noExt.md" }).Count -eq 0) 'no export ran for the path without an extension'
$starred = @($lists | Where-Object {
        @($_.Rows | Where-Object { $_.Title -ceq 'Exported Pages' -and $_.Star }).Count -eq 1 -and
        @($_.Rows | Where-Object { $_.Title -ceq 'Exported Canvas' -and $_.Star }).Count -eq 1
    })
Check ($starred.Count -ge 1) "both clicks on a row's star landed while the exports ran"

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
Check ($pages.Contains("**Q:** What is two plus two?`n**A:** Four")) 'the Pages .md holds its card'
Check ($pages.Contains('```rust') -and $pages.Contains('println!("exported");')) 'the Pages .md holds its Rust code block'
Check ($pagesLinks.Count -eq 4 -and $pagesDrawings.Count -eq 3 -and $pagesImages.Count -eq 1) "the Pages .md links three drawings and one image ($($pagesLinks -join ', '))"
Check ($pagesDrawings.Count -eq 3 -and ($pagesDrawings -join ',') -ceq 'Exported Pages files/drawing-1.png,Exported Pages files/drawing-2.png,Exported Pages files/drawing-3.png') "the Pages drawings are named in order next to the file ($($pagesDrawings -join ', '))"
Check ($pagesImages.Count -eq 1 -and $pagesImages[0] -ceq "Exported Pages files/$imageName") "the Pages image is named by its hash next to the file ($($pagesImages -join ', '))"
$missing = @($pagesLinks | Where-Object { -not (Test-Path -LiteralPath (Asset-Path $pagesMd $_)) })
Check ($missing.Count -eq 0 -and $pagesLinks.Count -eq 4) "every file the Pages .md links exists beside it ($($missing -join ', '))"
Check (@($pagesDrawings | Where-Object { $p = Asset-Path $pagesMd $_; Is-Png $p }).Count -eq 3) 'each Pages drawing is a PNG'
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
Check ($canvasImages.Count -eq 1 -and $stored.Count -eq 1 -and (Same-File (Asset-Path $canvasMd $canvasImages[0]) $storedPath)) 'the Canvas image is a byte-for-byte copy of the stored image'

$after = Get-Dump $dir
Check (($before -join "`n") -ceq ($after -join "`n")) "exporting wrote nothing in the data folder ($($before.Count) and $($after.Count) dump lines)"

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
if ($script:failures -gt 0) { "check-export failed: $($script:failures) of $($script:passes + $script:failures) checks"; exit 1 }
"check-export passed: $($script:passes) checks"
