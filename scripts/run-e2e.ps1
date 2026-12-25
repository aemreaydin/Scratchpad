<#
.SYNOPSIS
Unified E2E verification entrypoint for Scratchpad (Tier 1, workspace suites, static guards, optional live driver & bench).
#>
[CmdletBinding()]
param(
    [switch]$Live,
    [switch]$Bench
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Push-Location $RepoRoot
try {
    Write-Host "==> Formatting & static guards" -ForegroundColor Cyan
    cargo fmt --check
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & (Join-Path $PSScriptRoot "release-ops.ps1") -Action ui-guard
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & (Join-Path $PSScriptRoot "check-network-isolation.ps1")
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Host "==> Clippy (default + driver feature)" -ForegroundColor Cyan
    cargo clippy --workspace --all-targets --locked -- -D warnings
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo clippy -p scratchpad-app --features driver --all-targets --locked -- -D warnings
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Host "==> Tier 1 E2E & workspace tests" -ForegroundColor Cyan
    cargo test --workspace --locked
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    if ($Live) {
        Write-Host "==> Tier 2 live driver E2E" -ForegroundColor Cyan
        cargo test -p scratchpad-app --features driver --test e2e_driver --locked -- --nocapture
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }

    if ($Bench) {
        Write-Host "==> Live GUI/font/latency benchmark" -ForegroundColor Cyan
        cargo run --release --bin scratchpad -- --bench-latency
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
} finally {
    Pop-Location
}
