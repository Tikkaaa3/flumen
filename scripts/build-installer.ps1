# Builds the release exe and the per-user setup exe from installer\flumen.iss.
#   pwsh -File scripts/build-installer.ps1 [-OutDir <folder>]
# Writes Flumen-<version>-setup.exe, SHA256SUMS.txt and THIRD-PARTY-NOTICES.html
# into target\installer, and prints the setup exe's path last.
# -Define passes more ISPP defines, as `Name=Value`.
# -AppOnly builds only the two programs the installer ships, as the release
# workflow does. Without it the build also makes the example tools, such as
# seed.exe, that local checks like check-picks.ps1 run from target\release.
# Needs Inno Setup 6.3 or newer and cargo-about (see third-party-notices.ps1).
# .github\workflows\installer.yml runs this on GitHub's machines for releases.
param(
    [string]$OutDir = 'target\installer',
    [string[]]$Define = @(),
    [switch]$AppOnly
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

$version = Select-String -Path 'crates\flumen\Cargo.toml' -Pattern '^version = "([^"]+)"' | Select-Object -First 1
if (-not $version) { throw 'no version in crates\flumen\Cargo.toml' }
$version = $version.Matches[0].Groups[1].Value

# A running release build locks its exe, and cargo then fails with "Access is denied".
$releaseExe = (Join-Path (Get-Location) 'target\release\flumen.exe')
$running = Get-Process flumen -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $releaseExe }
if ($running) {
    throw "Flumen is running from target\release (pid $($running.Id -join ', ')). Close it, then build again."
}

# The installer ships the pinned PDFium beside the exe.
& "$PSScriptRoot/fetch-pdfium.ps1"

# The installer's build opens %APPDATA%\Flumen. Every other build opens
# %APPDATA%\Flumen-dev, so work in progress never touches real notes. The flumen
# command (flumen-cli) is built the same way, so it reaches the same folder.
$env:FLUMEN_INSTALLER_BUILD = '1'
try {
    if ($AppOnly) {
        cargo build --release --locked -q -p flumen -p flumen-cli --bins
    } else {
        cargo build --release --locked -q -p flumen -p flumen-store -p flumen-cli --bins --examples
    }
    if ($LASTEXITCODE -ne 0) { throw 'build failed' }
} finally {
    Remove-Item Env:FLUMEN_INSTALLER_BUILD -ErrorAction SilentlyContinue
}

# The setup installs these notices beside the app, and the release publishes them.
$notices = 'target\THIRD-PARTY-NOTICES.html'
& "$PSScriptRoot/third-party-notices.ps1" -Out $notices

$iscc = Find-Iscc
New-Item -ItemType Directory -Force $OutDir | Out-Null
$out = (Resolve-Path $OutDir).Path
& $iscc /Q "/DAppVersion=$version" @($Define | ForEach-Object { "/D$_" }) "/O$out" 'installer\flumen.iss'
if ($LASTEXITCODE -ne 0) { throw "iscc failed with exit code $LASTEXITCODE" }

# SHA256SUMS.txt in the format `sha256sum -c` reads: the hash, two spaces, the
# file name, and a line feed.
$setupName = "Flumen-$version-setup.exe"
$setup = Join-Path $out $setupName
$hash = (Get-FileHash -Algorithm SHA256 $setup).Hash.ToLowerInvariant()
[IO.File]::WriteAllText((Join-Path $out 'SHA256SUMS.txt'), "$hash  $setupName`n", [Text.UTF8Encoding]::new($false))
Copy-Item $notices (Join-Path $out 'THIRD-PARTY-NOTICES.html') -Force
$setup
