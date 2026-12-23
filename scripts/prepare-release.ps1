<#
.SYNOPSIS
Repeatable bump-and-tag helper for stable (X.Y.Z) and prerelease (X.Y.Z-alpha.N / -rc.N) releases.
Never pushes unless -Push is explicitly passed.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^\d+\.\d+\.\d+(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$')]
    [string]$Version,
    [string]$RepoRoot = "",
    [switch]$Commit,
    [switch]$SkipCliff
)

$ErrorActionPreference = "Stop"
if ([string]::IsNullOrWhiteSpace($RepoRoot)) {
    $RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
}
Import-Module (Join-Path $PSScriptRoot "lib/release-common.psm1") -Force

$status = & git -C $RepoRoot status --porcelain
if ($status) {
    throw "Working tree is dirty. Commit or stash changes before preparing a release.`n$status"
}

$tagName = "v$Version"
& git -C $RepoRoot rev-parse --verify --quiet "refs/tags/$tagName" | Out-Null
if ($LASTEXITCODE -eq 0) {
    throw "Tag $tagName already exists locally."
}
$hasOrigin = (& git -C $RepoRoot remote 2>$null) -contains "origin"
if ($hasOrigin) {
    $remoteTag = & git -C $RepoRoot ls-remote --tags origin "refs/tags/$tagName" 2>$null
    if ($LASTEXITCODE -eq 0 -and $remoteTag) {
        throw "Tag $tagName already exists on origin."
    }
}

# 1. Update [workspace.package] version in Cargo.toml and Packager.toml
$cargoPath = Join-Path $RepoRoot "Cargo.toml"
$cargoRaw = Get-Content -Raw -Path $cargoPath
$updated = [regex]::Replace(
    $cargoRaw,
    '(?ms)(^\[workspace\.package\].*?^\s*version\s*=\s*")[^"]+(")',
    "`${1}$Version`${2}",
    1
)
if ($updated -eq $cargoRaw) {
    throw "Failed to update [workspace.package] version in $cargoPath"
}
[System.IO.File]::WriteAllText($cargoPath, $updated, [System.Text.UTF8Encoding]::new($false))

$packagerPath = Join-Path $RepoRoot "Packager.toml"
$packagerRaw = Get-Content -Raw -Path $packagerPath
$packagerUpdated = [regex]::Replace(
    $packagerRaw,
    '(?m)(^\s*version\s*=\s*")[^"\r\n]+(")',
    "`${1}$Version`${2}",
    1
)
if ($packagerUpdated -eq $packagerRaw) {
    throw "Failed to update version in $packagerPath"
}
[System.IO.File]::WriteAllText($packagerPath, $packagerUpdated, [System.Text.UTF8Encoding]::new($false))

$plistPath = Join-Path $RepoRoot "packaging/macos/Info.plist"
if (Test-Path -LiteralPath $plistPath) {
    $plistRaw = Get-Content -Raw -Path $plistPath
    $plistUpdated = [regex]::Replace(
        $plistRaw,
        '(<key>CFBundleShortVersionString</key>\s*<string>)[^<]+(</string>)',
        "`${1}$Version`${2}"
    )
    $plistUpdated = [regex]::Replace(
        $plistUpdated,
        '(<key>CFBundleVersion</key>\s*<string>)[^<]+(</string>)',
        "`${1}$Version`${2}"
    )
    [System.IO.File]::WriteAllText($plistPath, $plistUpdated, [System.Text.UTF8Encoding]::new($false))
}

# 2. Refresh Cargo.lock deterministically
& cargo check --manifest-path $cargoPath --workspace
if ($LASTEXITCODE -ne 0) {
    throw "cargo check failed while refreshing Cargo.lock"
}

# 3. Generate CHANGELOG.md via git-cliff
$changelogPath = Join-Path $RepoRoot "CHANGELOG.md"
if (-not $SkipCliff) {
    $cliff = Get-Command git-cliff -ErrorAction SilentlyContinue
    if (-not $cliff) {
        throw "git-cliff not found on PATH. Install git-cliff or re-run with -SkipCliff."
    }
    & $cliff.Source --config (Join-Path $RepoRoot "cliff.toml") --tag $tagName --output $changelogPath
    if ($LASTEXITCODE -ne 0) {
        throw "git-cliff failed"
    }
}

# 4. Run schema changelog guard & version checks (without tag yet)
& (Join-Path $PSScriptRoot "check-schema-changelog.ps1") -RepoRoot $RepoRoot
if ($LASTEXITCODE -ne 0) {
    throw "check-schema-changelog.ps1 failed"
}

& (Join-Path $PSScriptRoot "verify-release-versions.ps1") -RepoRoot $RepoRoot
if ($LASTEXITCODE -ne 0) {
    throw "verify-release-versions.ps1 failed"
}

if ($Commit) {
    & git -C $RepoRoot add Cargo.toml Cargo.lock Packager.toml packaging/macos/Info.plist CHANGELOG.md
    & git -C $RepoRoot commit -m "chore(release): prepare $tagName"
    if ($LASTEXITCODE -ne 0) {
        throw "git commit failed"
    }
}

Write-Host "`nPrepared $tagName locally (no tag needed for develop -> master auto-release). Next commands:" -ForegroundColor Cyan
if (-not $Commit) {
    Write-Host "  git add Cargo.toml Cargo.lock Packager.toml packaging/macos/Info.plist CHANGELOG.md"
    Write-Host "  git commit -m `"chore(release): prepare $tagName`""
}
Write-Host "  git push origin develop"
Write-Host "  gh pr create --base master --head develop --title `"Release $tagName`""
