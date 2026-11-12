$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

# The kill tests fail on timing when anything else builds or runs on the PC,
# so they are ignored in `cargo test` and run here, alone.
$expected = 5

Write-Host '==> crash suite'
$output = cargo test -p focus-store --release --test crash -- --ignored 2>&1 | ForEach-Object { "$_" }
$code = $LASTEXITCODE
$output | Write-Host
if ($code -ne 0) {
    Write-Host 'crash check failed' -ForegroundColor Red
    exit $code
}

$ran = ($output | Select-String -Pattern '^test killed_\S+ \.\.\. ok$').Count
if ($ran -ne $expected) {
    Write-Host "crash check failed: $ran of $expected kill tests ran" -ForegroundColor Red
    exit 1
}
Write-Host "crash check passed ($ran kill tests)" -ForegroundColor Green
