# Writes the license notices of the Rust libraries in Flumen's two programs,
# flumen.exe and the flumen command, with `cargo about` and the settings in
# installer/about.toml. Install the tool once with:
#
#   cargo install cargo-about --locked --features cli
#
# Usage: pwsh -File scripts/third-party-notices.ps1 [-Out <file>]
# The flumen command's libraries are a subset of the app's, which the
# script checks before it writes the file.
param([string]$Out = 'target/THIRD-PARTY-NOTICES.html')

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    if (-not (Get-Command cargo-about -ErrorAction SilentlyContinue)) {
        throw 'cargo-about is missing. Install it with: cargo install cargo-about --locked --features cli'
    }

    # Every library in the command must also be in the app, or its notice
    # would be missing from a file generated from the app alone.
    $names = @{}
    $json = Join-Path ([IO.Path]::GetTempPath()) "flumen-about-$PID.json"
    foreach ($crate in 'flumen', 'flumen-cli') {
        # cargo about refuses a PowerShell pipe, so it writes a file.
        cargo about generate --locked --config installer/about.toml --manifest-path "crates/$crate/Cargo.toml" --format json --fail -o $json
        if ($LASTEXITCODE -ne 0) { throw "cargo about failed for $crate ($LASTEXITCODE)" }
        $found = @{}
        $parsed = Get-Content -Raw -LiteralPath $json | ConvertFrom-Json
        Remove-Item -LiteralPath $json
        foreach ($license in $parsed.licenses) {
            foreach ($use in $license.used_by) { $found["$($use.crate.name) $($use.crate.version)"] = $true }
        }
        $names[$crate] = $found
    }
    $missing = @($names['flumen-cli'].Keys | Where-Object { -not $names['flumen'].ContainsKey($_) })
    if ($missing.Count -gt 0) {
        throw "The flumen command uses libraries the app doesn't: $($missing -join ', ')"
    }

    $dir = Split-Path -Parent $Out
    if ($dir) { New-Item -ItemType Directory -Force $dir | Out-Null }
    cargo about generate --locked --config installer/about.toml --manifest-path crates/flumen/Cargo.toml --fail -o $Out installer/about.hbs
    if ($LASTEXITCODE -ne 0) { throw "cargo about failed ($LASTEXITCODE)" }
    Write-Host "Wrote $Out with the notices of $($names['flumen'].Count) libraries."
}
finally {
    Pop-Location
}
