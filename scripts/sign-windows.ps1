<#
.SYNOPSIS
Signs a Windows binary or installer with Authenticode via signtool.exe when signing secrets
are configured. Clean no-op (exit 0) for unsigned builds so CI and dry-runs never fail.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Path,
    [string]$TimestampUrl = "http://timestamp.digicert.com",
    [string]$ExpectedThumbprint = "",
    [switch]$RequireSigning
)

$ErrorActionPreference = "Stop"
Import-Module (Join-Path $PSScriptRoot "lib/release-common.psm1") -Force

if (-not (Test-Path -LiteralPath $Path)) {
    throw "Artifact not found for signing: $Path"
}

$certB64 = $env:WINDOWS_CERT_PFX_BASE64
$certPassword = $env:WINDOWS_CERT_PASSWORD

if ([string]::IsNullOrWhiteSpace($certB64) -or [string]::IsNullOrWhiteSpace($certPassword)) {
    if ($RequireSigning) {
        throw "Authenticode signing is required (REQUIRE_SIGNING=true) but WINDOWS_CERT_PFX_BASE64 / WINDOWS_CERT_PASSWORD are not set."
    }
    Write-Host "UNSIGNED: Authenticode signing secrets not configured; leaving $Path unsigned." -ForegroundColor Yellow
    Write-Host "          Users will see a Windows SmartScreen 'Unknown publisher' warning until a signing certificate is provisioned." -ForegroundColor Yellow
    exit 0
}

$signtoolPath = Find-WindowsSdkTool "signtool.exe"
if (-not $signtoolPath) {
    throw "signtool.exe not found; cannot sign $Path"
}

$tempPfx = Join-Path ([System.IO.Path]::GetTempPath()) ("scratchpad-sign-" + [Guid]::NewGuid().ToString("N") + ".pfx")
try {
    $bytes = [Convert]::FromBase64String($certB64)
    [System.IO.File]::WriteAllBytes($tempPfx, $bytes)

    if (-not [string]::IsNullOrWhiteSpace($ExpectedThumbprint)) {
        $cert = [System.Security.Cryptography.X509Certificates.X509Certificate2]::new($tempPfx, $certPassword)
        try {
            $actualTp = $cert.Thumbprint.Trim().ToLowerInvariant()
            $expectedTp = $ExpectedThumbprint.Trim().ToLowerInvariant()
            if ($actualTp -ne $expectedTp) {
                throw "PFX certificate thumbprint '$actualTp' does not match expected WINDOWS_CERT_THUMBPRINT '$expectedTp'"
            }
        } finally {
            $cert.Dispose()
        }
    }

    & $signtoolPath sign /fd sha256 /tr $TimestampUrl /td sha256 /f $tempPfx /p $certPassword $Path
    if ($LASTEXITCODE -ne 0) {
        throw "signtool sign failed with exit code $LASTEXITCODE"
    }

    & $signtoolPath verify /pa /all $Path
    if ($LASTEXITCODE -ne 0) {
        throw "signtool verify failed with exit code $LASTEXITCODE"
    }
    Write-Host "SIGNED: $Path" -ForegroundColor Green
}
finally {
    if (Test-Path -LiteralPath $tempPfx) {
        Remove-Item -LiteralPath $tempPfx -Force -ErrorAction SilentlyContinue
    }
}
