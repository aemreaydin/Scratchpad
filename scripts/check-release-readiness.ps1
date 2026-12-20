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

$failures = [System.Collections.Generic.List[string]]::new()
function Fail([string]$msg) {
    $script:failures.Add($msg)
    Write-Host "FAIL: $msg" -ForegroundColor Red
}
function Pass([string]$msg) {
    Write-Host "OK:   $msg" -ForegroundColor Green
}

function Parse-SemVer([string]$Raw) {
    if ($Raw -notmatch '^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$') {
        return $null
    }
    $pre = if ($Matches[4]) { $Matches[4] } else { "" }
    return [pscustomobject]@{
        Raw   = $Raw
        Major = [int64]$Matches[1]
        Minor = [int64]$Matches[2]
        Patch = [int64]$Matches[3]
        Pre   = $pre
    }
}

# Returns -1 if $A < $B, 0 if equal, 1 if $A > $B per SemVer 2.0.0 precedence.
function Compare-SemVer($A, $B) {
    foreach ($field in @("Major", "Minor", "Patch")) {
        if ($A.$field -lt $B.$field) { return -1 }
        if ($A.$field -gt $B.$field) { return 1 }
    }
    if ($A.Pre -eq $B.Pre) { return 0 }
    if ([string]::IsNullOrEmpty($A.Pre)) { return 1 }
    if ([string]::IsNullOrEmpty($B.Pre)) { return -1 }

    $ap = $A.Pre.Split('.')
    $bp = $B.Pre.Split('.')
    $max = [Math]::Max($ap.Length, $bp.Length)
    for ($i = 0; $i -lt $max; $i++) {
        if ($i -ge $ap.Length) { return -1 }
        if ($i -ge $bp.Length) { return 1 }
        $x = $ap[$i]; $y = $bp[$i]
        $xNum = $x -match '^\d+$'
        $yNum = $y -match '^\d+$'
        if ($xNum -and $yNum) {
            $xn = [int64]$x; $yn = [int64]$y
            if ($xn -lt $yn) { return -1 }
            if ($xn -gt $yn) { return 1 }
        } elseif ($xNum -and -not $yNum) {
            return -1
        } elseif (-not $xNum -and $yNum) {
            return 1
        } else {
            $cmp = [string]::CompareOrdinal($x, $y)
            if ($cmp -lt 0) { return -1 }
            if ($cmp -gt 0) { return 1 }
        }
    }
    return 0
}

# 1. Cargo.toml version
$cargoToml = Get-Content -Raw -Path (Join-Path $RepoRoot "Cargo.toml")
if ($cargoToml -notmatch '(?ms)^\[workspace\.package\].*?^\s*version\s*=\s*"([^"\r\n]+)"') {
    throw "Could not parse [workspace.package] version from Cargo.toml"
}
$verStr = $Matches[1]
$ver = Parse-SemVer $verStr
if ($null -eq $ver) {
    Fail "Cargo.toml version '$verStr' is not valid SemVer (expected X.Y.Z or X.Y.Z-alpha.N/-rc.N)"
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
    foreach ($crate in @("scratchpad-core", "scratchpad-storage", "scratchpad-platform", "scratchpad-crypto", "scratchpad-sync-core", "scratchpad-app")) {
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

# 3. Packager.toml version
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

# 4. CHANGELOG.md top section matches version and has non-empty notes
$changelogPath = Join-Path $RepoRoot "CHANGELOG.md"
if (-not (Test-Path -LiteralPath $changelogPath)) {
    Fail "CHANGELOG.md missing"
} else {
    $changelog = Get-Content -Raw -Path $changelogPath
    $sectionMatches = [regex]::Matches($changelog, '(?m)^## \[([^\]]+)\]')
    if ($sectionMatches.Count -eq 0) {
        Fail "CHANGELOG.md has no '## [version]' sections"
    } else {
        $top = $sectionMatches[0].Groups[1].Value
        if ($top -ne $verStr) {
            Fail "CHANGELOG.md top section is '[$top]', expected '[$verStr]'. Run prepare-release.ps1 before merging to master."
        } else {
            $startIdx = $sectionMatches[0].Index + $sectionMatches[0].Length
            $endIdx = if ($sectionMatches.Count -ge 2) { $sectionMatches[1].Index } else { $changelog.Length }
            $sectionBody = ($changelog.Substring($startIdx, $endIdx - $startIdx) -replace '(?m)^ - \d{4}-\d{2}-\d{2}\s*$', '').Trim()
            if ([string]::IsNullOrWhiteSpace($sectionBody)) {
                Fail "CHANGELOG.md section '[$verStr]' is empty"
            } else {
                Pass "CHANGELOG.md top section '[$verStr]' present and non-empty"
            }
        }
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
            $remoteLines = & git -C $RepoRoot ls-remote --tags --refs origin "refs/tags/v*" 2>$null
            if ($LASTEXITCODE -eq 0 -and $remoteLines) {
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
        Fail "Tag '$tagName' already exists. Bump Cargo.toml, Packager.toml, and CHANGELOG.md before merging to master."
    } else {
        Pass "Tag '$tagName' does not exist yet"
    }

    $highestTag = $null
    foreach ($t in $uniqueTags) {
        $parsed = Parse-SemVer ($t.TrimStart('v'))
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
