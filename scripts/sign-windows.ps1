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
    [switch]$RequireSigning
)

$ErrorActionPreference = "Stop"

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

$kitCandidates = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin\*\x64\signtool.exe" -ErrorAction SilentlyContinue |
    Sort-Object {
        $seg = $_.Directory.Parent.Name
        $v = [version]"0.0.0.0"
        if ([version]::TryParse($seg, [ref]$v)) { $v } else { [version]"0.0.0.0" }
    }
$signtoolPath = if ($kitCandidates) {
    $kitCandidates[-1].FullName
} else {
    $st = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($st) { $st.Source } else { $null }
}
if (-not $signtoolPath) {
    throw "signtool.exe not found; cannot sign $Path"
}

$tempPfx = Join-Path ([System.IO.Path]::GetTempPath()) ("scratchpad-sign-" + [Guid]::NewGuid().ToString("N") + ".pfx")
try {
    $bytes = [Convert]::FromBase64String($certB64)
    [System.IO.File]::WriteAllBytes($tempPfx, $bytes)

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
