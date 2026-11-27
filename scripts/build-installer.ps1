# Builds the release exe and the per-user setup exe from installer\focus.iss.
#   pwsh -File scripts/build-installer.ps1 [-OutDir <folder>]
# Writes target\installer\Focus-<version>-setup.exe and prints its path.
# -Define passes more ISPP defines, as `Name=Value`.
param(
    [string]$OutDir = 'target\installer',
    [string[]]$Define = @()
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

function Find-Iscc {
    $onPath = Get-Command iscc -ErrorAction SilentlyContinue
    if ($onPath) { return $onPath.Source }
    foreach ($key in 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Inno Setup 6_is1',
        'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Inno Setup 6_is1',
        'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Inno Setup 6_is1') {
        $dir = (Get-ItemProperty $key -ErrorAction SilentlyContinue).InstallLocation
        if ($dir -and (Test-Path (Join-Path $dir 'ISCC.exe'))) { return Join-Path $dir 'ISCC.exe' }
    }
    throw 'Inno Setup 6.3 or newer is missing. Install it with: winget install --id JRSoftware.InnoSetup -e --scope user'
}

$version = Select-String -Path 'crates\focus\Cargo.toml' -Pattern '^version = "([^"]+)"' | Select-Object -First 1
if (-not $version) { throw 'no version in crates\focus\Cargo.toml' }
$version = $version.Matches[0].Groups[1].Value

# A running release build locks its exe, and cargo then fails with "Access is denied".
$releaseExe = (Join-Path (Get-Location) 'target\release\focus.exe')
$running = Get-Process focus -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $releaseExe }
if ($running) {
    throw "Focus is running from target\release (pid $($running.Id -join ', ')). Close it, then build again."
}

# The installer ships the pinned PDFium beside the exe.
& "$PSScriptRoot/fetch-pdfium.ps1"

# The installer's build opens %APPDATA%\Focus. Every other build opens
# %APPDATA%\Focus-dev, so work in progress never touches real notes. The focus
# command (focus-cli) is built the same way, so it reaches the same folder.
$env:FOCUS_INSTALLER_BUILD = '1'
try {
    cargo build --release -q -p focus -p focus-store -p focus-cli --bins --examples
    if ($LASTEXITCODE -ne 0) { throw 'build failed' }
} finally {
    Remove-Item Env:FOCUS_INSTALLER_BUILD -ErrorAction SilentlyContinue
}

$iscc = Find-Iscc
New-Item -ItemType Directory -Force $OutDir | Out-Null
$out = (Resolve-Path $OutDir).Path
& $iscc /Q "/DAppVersion=$version" @($Define | ForEach-Object { "/D$_" }) "/O$out" 'installer\focus.iss'
if ($LASTEXITCODE -ne 0) { throw "iscc failed with exit code $LASTEXITCODE" }
Join-Path $out "Focus-$version-setup.exe"
