<#
.SYNOPSIS
Verifies a branch/PR is ready to auto-release on merge to master:
1. Cargo.toml [workspace.package] version is valid SemVer
2. Cargo.lock matches Cargo.toml version for all workspace crates
3. Packager.toml version matches Cargo.toml version
4. CHANGELOG.md top section is ## [<version>] (not [Unreleased]) and non-empty
5. Version is strictly greater than the highest existing vX.Y.Z* release tag
6. Tag v<version> does not already exist locally (or on origin with -CheckRemoteTag)
7. Storage schema version changelog guard passes
#>
[CmdletBinding()]
param(
    [string]$RepoRoot = "",
    [string]$BaseRef = "",
    [switch]$CheckRemoteTag
)

$ErrorActionPreference = "Stop"
if ([string]::IsNullOrWhiteSpace($RepoRoot)) {
    $RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
}
Import-Module (Join-Path $PSScriptRoot "lib/release-common.psm1") -Force

$failures = [System.Collections.Generic.List[string]]::new()
function Fail([string]$msg) {
    $script:failures.Add($msg)
    Write-Host "FAIL: $msg" -ForegroundColor Red
}
function Pass([string]$msg) {
    Write-Host "OK:   $msg" -ForegroundColor Green
}

# 1. Cargo.toml version
$verStr = Get-WorkspaceVersion $RepoRoot
$ver = ConvertTo-SemVer $verStr
if ($null -eq $ver) {
    Fail "Cargo.toml version '$verStr' is not valid SemVer (expected X.Y.Z or X.Y.Z-prerelease)"
} else {
    Pass "Cargo.toml version: $verStr"
}

# 2. Cargo.lock workspace crate versions
$lockPath = Join-Path $RepoRoot "Cargo.lock"
if (-not (Test-Path -LiteralPath $lockPath)) {
    Fail "Cargo.lock missing"
} else {
    $lockRaw = Get-Content -Raw -Path $lockPath
    $lockMismatches = @()
    foreach ($crate in (Get-WorkspaceCrates $RepoRoot)) {
        $pat = "(?ms)^\[\[package\]\]\s*name\s*=\s*`"$([regex]::Escape($crate))`"\s*version\s*=\s*`"([^`"\r\n]+)`""
        if ($lockRaw -notmatch $pat) {
            $lockMismatches += "$crate (missing)"
        } elseif ($Matches[1] -ne $verStr) {
            $lockMismatches += "$crate ($($Matches[1]) != $verStr)"
        }
    }
    if ($lockMismatches.Count -gt 0) {
        Fail "Cargo.lock version mismatch: $($lockMismatches -join ', '). Run 'cargo check --workspace' to refresh Cargo.lock."
    } else {
        Pass "Cargo.lock matches $verStr for all workspace crates"
    }
}

# 3. Packager.toml and packaging/macos/Info.plist versions
$packagerPath = Join-Path $RepoRoot "Packager.toml"
if (-not (Test-Path -LiteralPath $packagerPath)) {
    Fail "Packager.toml missing"
} else {
    $packagerRaw = Get-Content -Raw -Path $packagerPath
    if ($packagerRaw -notmatch '(?m)^\s*version\s*=\s*"([^"\r\n]+)"') {
        Fail "Could not parse version from Packager.toml"
    } else {
        $packVer = $Matches[1]
        if ($packVer -ne $verStr) {
            Fail "Packager.toml version '$packVer' != Cargo.toml '$verStr'"
        } else {
            Pass "Packager.toml version: $packVer"
        }
    }
}

$plistCheck = Test-InfoPlistVersion $RepoRoot $verStr
if (-not $plistCheck.Ok) {
    Fail $plistCheck.Message
} else {
    Pass $plistCheck.Message
}

# 4. CHANGELOG.md top section matches version and has non-empty notes
$sections = Get-ChangelogSections $RepoRoot
if ($sections.Count -eq 0) {
    Fail "CHANGELOG.md missing or has no '## [version]' sections"
} else {
    $top = $sections[0]
    if ($top.Version -ne $verStr) {
        Fail "CHANGELOG.md top section is '[$($top.Version)]', expected '[$verStr]'. Run prepare-release.ps1 before merging to master."
    } elseif ([string]::IsNullOrWhiteSpace($top.Body)) {
        Fail "CHANGELOG.md section '[$verStr]' is empty"
    } else {
        Pass "CHANGELOG.md top section '[$verStr]' present and non-empty"
    }
}

# 5. Tag uniqueness + strictly greater than highest existing release tag
$tagName = "v$verStr"
if ($null -ne $ver) {
    $rawTags = @()
    $localTags = & git -C $RepoRoot tag -l "v*" 2>$null
    if ($LASTEXITCODE -eq 0 -and $localTags) {
        $rawTags += $localTags
    }
    if ($CheckRemoteTag) {
        $hasOrigin = (& git -C $RepoRoot remote 2>$null) -contains "origin"
        if ($hasOrigin) {
            $remoteLines = & git -C $RepoRoot ls-remote --tags --refs origin "refs/tags/v*" 2>&1
            if ($LASTEXITCODE -ne 0) {
                Fail "git ls-remote failed while checking remote tags: $remoteLines"
            } elseif ($remoteLines) {
                foreach ($line in $remoteLines) {
                    if ($line -match 'refs/tags/(.+)$') {
                        $rawTags += $Matches[1].Trim()
                    }
                }
            }
        }
    }
    $uniqueTags = @($rawTags | Sort-Object -Unique)

    if ($uniqueTags -contains $tagName) {
        Fail "Tag '$tagName' already exists. Bump Cargo.toml, Packager.toml, Info.plist, and CHANGELOG.md before merging to master."
    } else {
        Pass "Tag '$tagName' does not exist yet"
    }

    $highestTag = $null
    foreach ($t in $uniqueTags) {
        $parsed = ConvertTo-SemVer ($t.TrimStart('v'))
        if ($null -eq $parsed) { continue }
        if ($null -eq $highestTag -or (Compare-SemVer $parsed $highestTag) -gt 0) {
            $highestTag = $parsed
        }
    }
    if ($null -ne $highestTag) {
        if ((Compare-SemVer $ver $highestTag) -le 0) {
            Fail "Version '$verStr' must be strictly greater than latest release tag 'v$($highestTag.Raw)'"
        } else {
            Pass "Version '$verStr' > latest release tag 'v$($highestTag.Raw)'"
        }
    } else {
        Pass "No prior vX.Y.Z release tags found (initial release)"
    }
}

# 6. Storage schema version changelog guard
$schemaArgs = @{ RepoRoot = $RepoRoot }
if (-not [string]::IsNullOrWhiteSpace($BaseRef)) {
    $schemaArgs.BaseRef = $BaseRef
}
& (Join-Path $PSScriptRoot "check-schema-changelog.ps1") @schemaArgs
if ($LASTEXITCODE -ne 0) {
    Fail "check-schema-changelog.ps1 failed"
}

if ($failures.Count -gt 0) {
    Write-Host "`nRelease readiness check failed with $($failures.Count) issue(s)." -ForegroundColor Red
    exit 1
}
Write-Host "`nRelease readiness check PASSED for $tagName." -ForegroundColor Green
