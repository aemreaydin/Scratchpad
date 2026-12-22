<#
.SYNOPSIS
Generates, signs (ECDSA P-256 SHA-256 IEEE P1363), and self-verifies update-manifest.json
and update-manifest.json.sig for GitHub Releases.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet("GenerateAndSign", "Verify")]
    [string]$Mode,

    [Parameter(Mandatory = $true)]
    [string]$DistDir,

    [string]$Version = "",
    [string]$Repo = "aemreaydin/Scratchpad",
    [UInt64]$Sequence = 0,
    [string]$KeyId = "2026-release-1",
    [switch]$AuthenticodeRequired,
    [string]$AuthenticodeThumbprint = "",
    [int]$ExpiryDays = 180,
    [switch]$Yanked,
    [switch]$AllowEphemeralKey,
    [string]$PublicKeyXyBase64 = "",
    [string]$RepoRoot = ""
)

$ErrorActionPreference = "Stop"
if ([string]::IsNullOrWhiteSpace($RepoRoot)) {
    $RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
}
Import-Module (Join-Path $PSScriptRoot "lib/release-common.psm1") -Force

function Get-Sha256Hex([string]$Path) {
    return (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLowerInvariant()
}

function Load-SigningEcdsa {
    $pk8B64 = $env:UPDATE_MANIFEST_SIGNING_KEY_PK8_B64
    if (-not [string]::IsNullOrWhiteSpace($pk8B64)) {
        $ecdsa = [System.Security.Cryptography.ECDsa]::Create()
        $pk8Bytes = [Convert]::FromBase64String($pk8B64.Trim())
        $read = 0
        $ecdsa.ImportPkcs8PrivateKey($pk8Bytes, [ref]$read)
        return [pscustomobject]@{ Key = $ecdsa; Ephemeral = $false }
    }
    if ($AllowEphemeralKey) {
        Write-Host "DRY-RUN: UPDATE_MANIFEST_SIGNING_KEY_PK8_B64 not set; generating ephemeral P-256 key for self-verification." -ForegroundColor Yellow
        $ecdsa = [System.Security.Cryptography.ECDsa]::Create([System.Security.Cryptography.ECCurve+NamedCurves]::nistP256)
        return [pscustomobject]@{ Key = $ecdsa; Ephemeral = $true }
    }
    throw "UPDATE_MANIFEST_SIGNING_KEY_PK8_B64 secret is required to publish a signed update manifest."
}

function Verify-ManifestFile([string]$ManifestPath, [string]$SigPath, [byte[]]$PubXyBytes) {
    if (-not (Test-Path -LiteralPath $ManifestPath)) { throw "Missing manifest: $ManifestPath" }
    if (-not (Test-Path -LiteralPath $SigPath)) { throw "Missing signature: $SigPath" }

    $manifestBytes = [System.IO.File]::ReadAllBytes($ManifestPath)
    $sigEnv = Get-Content -Raw -LiteralPath $SigPath | ConvertFrom-Json
    if ($sigEnv.algorithm -ne "ecdsa-p256-sha256-p1363") {
        throw "Unexpected signature algorithm: $($sigEnv.algorithm)"
    }
    $sigBytes = [Convert]::FromBase64String($sigEnv.signature_base64)
    if ($sigBytes.Length -ne 64) {
        throw "Expected 64-byte IEEE P1363 signature, got $($sigBytes.Length)"
    }
    if ($PubXyBytes.Length -ne 64) {
        throw "Expected 64-byte uncompressed P-256 public key (X||Y)"
    }

    $params = [System.Security.Cryptography.ECParameters]::new()
    $params.Curve = [System.Security.Cryptography.ECCurve+NamedCurves]::nistP256
    $q = [System.Security.Cryptography.ECPoint]::new()
    $q.X = $PubXyBytes[0..31]
    $q.Y = $PubXyBytes[32..63]
    $params.Q = $q

    $ecdsa = [System.Security.Cryptography.ECDsa]::Create($params)
    try {
        $ok = $ecdsa.VerifyData(
            $manifestBytes,
            $sigBytes,
            [System.Security.Cryptography.HashAlgorithmName]::SHA256,
            [System.Security.Cryptography.DSASignatureFormat]::IeeeP1363FixedFieldConcatenation
        )
        if (-not $ok) {
            throw "ECDSA P-256 signature verification FAILED for $ManifestPath"
        }
    } finally {
        $ecdsa.Dispose()
    }

    $manifest = [System.Text.Encoding]::UTF8.GetString($manifestBytes) | ConvertFrom-Json
    if ($manifest.schema_version -ne 1) { throw "Unsupported manifest schema_version: $($manifest.schema_version)" }
    if ($manifest.sequence -lt 1) { throw "Manifest sequence must be >= 1" }
    if ($null -eq (ConvertTo-SemVer $manifest.version)) {
        throw "Manifest version is not pure SemVer: $($manifest.version)"
    }
    if ($manifest.expires_at_unix -le $manifest.published_at_unix) {
        throw "Manifest expires_at_unix must be > published_at_unix"
    }
    foreach ($asset in $manifest.assets) {
        $filePath = Join-Path $DistDir $asset.filename
        if (-not (Test-Path -LiteralPath $filePath)) { throw "Manifest references missing asset: $filePath" }
        $actualLen = (Get-Item -LiteralPath $filePath).Length
        if ($actualLen -ne $asset.size_bytes) { throw "Size mismatch for $($asset.filename)" }
        $actualHash = Get-Sha256Hex $filePath
        if ($actualHash -ne $asset.sha256_hex) { throw "SHA-256 mismatch for $($asset.filename)" }
    }
    Write-Host "OK:   Verified signed update-manifest.json ($($manifest.version), seq=$($manifest.sequence), key=$($sigEnv.key_id))" -ForegroundColor Green
}

$resolvedDist = (Resolve-Path -LiteralPath $DistDir).Path
$manifestPath = Join-Path $resolvedDist "update-manifest.json"
$sigPath = Join-Path $resolvedDist "update-manifest.json.sig"

if ($Mode -eq "Verify") {
    $pubBytes = if (-not [string]::IsNullOrWhiteSpace($PublicKeyXyBase64)) {
        [Convert]::FromBase64String($PublicKeyXyBase64.Trim())
    } else {
        $loaded = Load-SigningEcdsa
        try {
            $p = $loaded.Key.ExportParameters($false)
            [byte[]]($p.Q.X + $p.Q.Y)
        } finally {
            $loaded.Key.Dispose()
        }
    }
    Verify-ManifestFile $manifestPath $sigPath $pubBytes
    exit 0
}

if ([string]::IsNullOrWhiteSpace($Version)) { throw "-Version is required in GenerateAndSign mode." }
if ($null -eq (ConvertTo-SemVer $Version)) {
    throw "Version '$Version' must be pure SemVer (no +build)."
}

if ($ExpiryDays -lt 1 -or $ExpiryDays -gt 180) {
    throw "ExpiryDays must be between 1 and 180."
}
$nowUnix = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
$expiresUnix = $nowUnix + ($ExpiryDays * 86400)
$effSeq = if ($Sequence -gt 0) { $Sequence } else { [UInt64]$nowUnix }
$channel = if ($Version.Contains('-')) { "prerelease" } else { "stable" }
$tag = "v$Version"
$baseDownloadUrl = "https://github.com/$Repo/releases/download/$tag"
$releaseUrl = "https://github.com/$Repo/releases/tag/$tag"
$assetNames = Get-ReleaseAssetNames $Version

$notesPath = Join-Path $resolvedDist "RELEASE_NOTES.md"
$notes = if (Test-Path -LiteralPath $notesPath) {
    $raw = [System.IO.File]::ReadAllText($notesPath, [System.Text.Encoding]::UTF8).Trim()
    if ($raw.Length -gt 8192) {
        $cut = $raw.LastIndexOf("`n", 8192)
        if ($cut -gt 0) { $raw.Substring(0, $cut).TrimEnd() } else { $raw.Substring(0, 8192) }
    } else { $raw }
} else {
    ""
}

$assets = [System.Collections.Generic.List[object]]::new()
$setupName = $assetNames.SetupExe
$setupPath = Join-Path $resolvedDist $setupName
if (Test-Path -LiteralPath $setupPath) {
    $setupEntry = [ordered]@{
        os                    = "windows"
        arch                  = "x86_64"
        kind                  = "nsis_installer"
        filename              = $setupName
        url                   = "$baseDownloadUrl/$setupName"
        size_bytes            = (Get-Item -LiteralPath $setupPath).Length
        sha256_hex            = Get-Sha256Hex $setupPath
        authenticode_required = [bool]$AuthenticodeRequired
    }
    if (-not [string]::IsNullOrWhiteSpace($AuthenticodeThumbprint)) {
        $setupEntry.authenticode_thumbprint = $AuthenticodeThumbprint.Trim().ToLowerInvariant()
    }
    $assets.Add($setupEntry)
}

$zipName = $assetNames.PortableZip
$zipPath = Join-Path $resolvedDist $zipName
if (Test-Path -LiteralPath $zipPath) {
    $assets.Add([ordered]@{
        os                    = "windows"
        arch                  = "x86_64"
        kind                  = "portable_zip"
        filename              = $zipName
        url                   = "$baseDownloadUrl/$zipName"
        size_bytes            = (Get-Item -LiteralPath $zipPath).Length
        sha256_hex            = Get-Sha256Hex $zipPath
        authenticode_required = $false
    })
}

$macDmgName = $assetNames.MacDmg
$macDmgPath = Join-Path $resolvedDist $macDmgName
if (Test-Path -LiteralPath $macDmgPath) {
    $assets.Add([ordered]@{
        os                    = "macos"
        arch                  = "aarch64"
        kind                  = "mac_os_dmg"
        filename              = $macDmgName
        url                   = "$baseDownloadUrl/$macDmgName"
        size_bytes            = (Get-Item -LiteralPath $macDmgPath).Length
        sha256_hex            = Get-Sha256Hex $macDmgPath
        authenticode_required = $false
    })
}

if ($assets.Count -eq 0) {
    throw "No release assets found in $resolvedDist for version $Version"
}

$manifestObj = [ordered]@{
    schema_version    = 1
    sequence          = $effSeq
    version           = $Version
    channel           = $channel
    published_at_unix = $nowUnix
    expires_at_unix   = $expiresUnix
    yanked            = [bool]$Yanked
    release_notes     = $notes
    release_url       = $releaseUrl
    assets            = @($assets)
}

$manifestJson = ($manifestObj | ConvertTo-Json -Depth 6) + "`n"
$manifestBytes = [System.Text.UTF8Encoding]::new($false).GetBytes($manifestJson)
[System.IO.File]::WriteAllBytes($manifestPath, $manifestBytes)

$loaded = Load-SigningEcdsa
try {
    $sigBytes = $loaded.Key.SignData(
        $manifestBytes,
        [System.Security.Cryptography.HashAlgorithmName]::SHA256,
        [System.Security.Cryptography.DSASignatureFormat]::IeeeP1363FixedFieldConcatenation
    )
    $sigEnv = [ordered]@{
        key_id           = $KeyId
        algorithm        = "ecdsa-p256-sha256-p1363"
        signature_base64 = [Convert]::ToBase64String($sigBytes)
    }
    $sigJson = ($sigEnv | ConvertTo-Json -Depth 3) + "`n"
    [System.IO.File]::WriteAllText($sigPath, $sigJson, [System.Text.UTF8Encoding]::new($false))

    $pubParams = $loaded.Key.ExportParameters($false)
    [byte[]]$pubXy = $pubParams.Q.X + $pubParams.Q.Y
    if (-not $loaded.Ephemeral) {
        $trustedKeys = Get-TrustedManifestKeys $RepoRoot
        $anchor = $trustedKeys | Where-Object { $_.KeyId -eq $KeyId -and $_.Status -eq "Active" } | Select-Object -First 1
        if ($null -eq $anchor) {
            throw "KeyId '$KeyId' is not an Active entry in TRUSTED_MANIFEST_KEYS (crates/scratchpad-platform/src/update/manifest.rs)."
        }
        if (-not [System.Linq.Enumerable]::SequenceEqual([byte[]]$pubXy, [byte[]]$anchor.PubXy)) {
            throw "Signing key public coordinates do not match pinned TRUSTED_MANIFEST_KEYS entry '$KeyId'."
        }
        Verify-ManifestFile $manifestPath $sigPath $anchor.PubXy
    } else {
        Verify-ManifestFile $manifestPath $sigPath $pubXy
    }
} finally {
    $loaded.Key.Dispose()
}
