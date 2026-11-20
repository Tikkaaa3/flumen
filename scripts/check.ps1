$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

$steps = @(
    # The pinned PDFium the app and its tests load, fetched once and checked
    # against its SHA-256.
    @{ name = 'pdfium'; cmd = { pwsh -NoProfile -File "$PSScriptRoot/fetch-pdfium.ps1" } },
    @{ name = 'fmt'; cmd = { cargo fmt --all --check } },
    @{ name = 'clippy'; cmd = { cargo clippy --workspace --all-targets --release -- -D warnings } },
    @{ name = 'test'; cmd = { cargo test --workspace --release } },
    @{ name = 'build'; cmd = { cargo build --workspace --release --bins --examples } }
)

foreach ($step in $steps) {
    Write-Host "==> $($step.name)"
    & $step.cmd
    if ($LASTEXITCODE -ne 0) {
        Write-Host "check failed at $($step.name)" -ForegroundColor Red
        exit $LASTEXITCODE
    }
}
Write-Host 'check passed' -ForegroundColor Green
