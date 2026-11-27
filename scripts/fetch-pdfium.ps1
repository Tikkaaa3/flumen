# Fetches the pinned PDFium build into target\pdfium, once.
#   pwsh -File scripts/fetch-pdfium.ps1
# The release, its file, and the file's SHA-256 are pinned below. A download
# whose hash differs is refused and deleted, and nothing is unpacked from it.
# The crate's build script copies target\pdfium\bin\pdfium.dll next to every
# built flumen.exe, and the installer ships it from there. check.ps1 and
# build-installer.ps1 run this first, so a fresh clone needs no setup.
#
# pdfium-render's `pdfium_8125` feature in crates\flumen\Cargo.toml matches
# this release. Change both together.
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

$release = 'chromium/8125'
$file = 'pdfium-win-x64.tgz'
$sha256 = '9a964261760cff52570aabf038ab346d3a5034dd8b30d0d5fe8861235d356b8b'
$url = "https://github.com/bblanchon/pdfium-binaries/releases/download/$release/$file"

$dir = Join-Path (Get-Location) 'target\pdfium'
$dll = Join-Path $dir 'bin\pdfium.dll'
$stamp = Join-Path $dir 'release.txt'
$want = "$release $sha256"
if ((Test-Path $dll) -and (Test-Path $stamp) -and ((Get-Content $stamp -Raw).Trim() -eq $want)) {
    return
}

New-Item -ItemType Directory -Force $dir | Out-Null
$download = Join-Path $dir $file
Write-Host "Fetching PDFium $release"
$ProgressPreference = 'SilentlyContinue'
Invoke-WebRequest -Uri $url -OutFile $download -UseBasicParsing
$got = (Get-FileHash -Algorithm SHA256 $download).Hash.ToLowerInvariant()
if ($got -ne $sha256) {
    Remove-Item -Force $download
    throw "PDFium download from $url has SHA-256 $got, not the pinned $sha256. Refused."
}
# The stamp says a whole unpack finished, so it goes before anything is
# unpacked and comes back only once the DLL is there: a run stopped halfway
# leaves no stamp, and the next run unpacks again.
if (Test-Path $stamp) { Remove-Item -Force $stamp }
foreach ($old in 'bin', 'licenses', 'include', 'lib') {
    Remove-Item -Recurse -Force (Join-Path $dir $old) -ErrorAction SilentlyContinue
}
# Windows' own bsdtar: a GNU tar earlier on PATH reads C: as a remote host.
& (Join-Path $env:SystemRoot 'System32\tar.exe') -xzf $download -C $dir bin/pdfium.dll LICENSE VERSION licenses
if ($LASTEXITCODE -ne 0) { throw "tar could not unpack $download" }
Remove-Item -Force $download
if (-not (Test-Path $dll)) { throw "$file holds no bin/pdfium.dll" }
Set-Content -Path $stamp -Value $want -NoNewline
Write-Host "PDFium $release is in $dir"
