$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

# The kill tests are slow, so `cargo test` skips them and this runs them.
# They check what the store said it committed, not the clock, so they can
# run beside other work.
$expected = 5

Write-Host '==> crash suite'
$output = cargo test -p flumen-store --release --test crash -- --ignored --show-output 2>&1 | ForEach-Object { "$_" }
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
$output | Select-String -Pattern 'waits for a commit|kills: ' | ForEach-Object { Write-Host $_.Line }
Write-Host "crash check passed ($ran kill tests)" -ForegroundColor Green
