<#
.SYNOPSIS
Verifies zero version drift across all 6 release surfaces:
1. Cargo.toml ([workspace.package] version)
2. PE VERSIONINFO (FileVersion, ProductVersion, FileDescription, ProductName, Comments)
3. CLI --version output
4. Packaging config/artifact metadata (Packager.toml + built NSIS installer PE header)
5. CHANGELOG.md top released section
6. Git tag vX.Y.Z (when -Tag is provided or GITHUB_REF is refs/tags/v*)
#>
[CmdletBinding()]
param(
    [string]$RepoRoot = "",
    [string]$ExePath = "",
    [string]$InstallerPath = "",
    [string]$Tag = "",
    [string]$ExpectedCommit = "",
    [switch]$AllowUnreleased,
    [switch]$RequireClean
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

# 1. Cargo.toml [workspace.package] version
$cargoTomlPath = Join-Path $RepoRoot "Cargo.toml"
$cargoToml = Get-Content -Raw -Path $cargoTomlPath
if ($cargoToml -notmatch '(?ms)^\[workspace\.package\].*?^\s*version\s*=\s*"([^"\r\n]+)"') {
    throw "Could not parse [workspace.package] version from $cargoTomlPath"
}
$cargoVersion = $Matches[1]
if ($cargoVersion -notmatch '^\d+\.\d+\.\d+(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$') {
    Fail "Cargo.toml version '$cargoVersion' is not valid SemVer"
} else {
    Pass "Surface 1 (Cargo.toml): $cargoVersion"
}

$expectedCore = ($cargoVersion -split '[-+]')[0]

# Expected commit SHA
if ([string]::IsNullOrWhiteSpace($ExpectedCommit)) {
    if ($env:GITHUB_SHA -and $env:GITHUB_SHA -match '^[0-9a-fA-F]{40}$') {
        $ExpectedCommit = $env:GITHUB_SHA.ToLowerInvariant()
    } else {
        $gitSha = (& git -C $RepoRoot rev-parse HEAD 2>$null)
        if ($LASTEXITCODE -eq 0 -and $gitSha) {
            $ExpectedCommit = $gitSha.Trim().ToLowerInvariant()
        }
    }
}
$expectedShortSha = if ($ExpectedCommit -and $ExpectedCommit.Length -ge 7) {
    $ExpectedCommit.Substring(0, 7)
} else {
    ""
}

# 2. PE VERSIONINFO of scratchpad.exe
if (-not [string]::IsNullOrWhiteSpace($ExePath)) {
    if (-not (Test-Path -LiteralPath $ExePath)) {
        Fail "Surface 2 (PE VERSIONINFO): executable not found at $ExePath"
    } else {
        $vi = [System.Diagnostics.FileVersionInfo]::GetVersionInfo((Resolve-Path -LiteralPath $ExePath).Path)
        $peFileVer = ($vi.FileVersion + "").Trim()
        $peProdVer = ($vi.ProductVersion + "").Trim()
        $peDesc = ($vi.FileDescription + "").Trim()
        $peProdName = ($vi.ProductName + "").Trim()
        $peComments = ($vi.Comments + "").Trim()

        $peFileBase = ($peFileVer -split '\+')[0]
        $peProdBase = ($peProdVer -split '\+')[0]

        if ($peFileBase -ne $cargoVersion) {
            Fail "Surface 2 (PE FileVersion): '$peFileVer' does not match Cargo.toml '$cargoVersion'"
        } elseif ($peProdBase -ne $cargoVersion) {
            Fail "Surface 2 (PE ProductVersion): '$peProdVer' does not match Cargo.toml '$cargoVersion'"
        } elseif ($peProdName -ne "Scratchpad") {
            Fail "Surface 2 (PE ProductName): expected 'Scratchpad', got '$peProdName'"
        } elseif ([string]::IsNullOrWhiteSpace($peDesc)) {
            Fail "Surface 2 (PE FileDescription): empty"
        } elseif ($expectedShortSha -and ($peFileVer -notmatch [regex]::Escape($expectedShortSha))) {
            Fail "Surface 2 (PE FileVersion): '$peFileVer' missing expected short SHA '$expectedShortSha'"
        } elseif ($ExpectedCommit -and ($peComments -notmatch [regex]::Escape("commit=$ExpectedCommit"))) {
            Fail "Surface 2 (PE Comments): '$peComments' missing 'commit=$ExpectedCommit'"
        } elseif ($RequireClean -and ($peFileVer -match '\.dirty$' -or $peComments -match 'dirty=true')) {
            Fail "Surface 2 (PE VERSIONINFO): release build must not be dirty (FileVersion='$peFileVer', Comments='$peComments')"
        } else {
            Pass "Surface 2 (PE VERSIONINFO): FileVersion=$peFileVer ProductVersion=$peProdVer ProductName=$peProdName"
        }

        # Numeric 4-part version check
        $numericExpected = "$expectedCore.0"
        $numericActual = "$($vi.FileMajorPart).$($vi.FileMinorPart).$($vi.FileBuildPart).$($vi.FilePrivatePart)"
        if ($numericActual -ne $numericExpected) {
            Fail "Surface 2 (PE numeric FILEVERSION): '$numericActual' != '$numericExpected'"
        } else {
            Pass "Surface 2 (PE numeric FILEVERSION): $numericActual"
        }
    }
}

# 3. CLI --version output
if (-not [string]::IsNullOrWhiteSpace($ExePath) -and (Test-Path -LiteralPath $ExePath)) {
    $resolvedExe = (Resolve-Path -LiteralPath $ExePath).Path
    $psi = [System.Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = $resolvedExe
    $psi.Arguments = "--version"
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $proc = [System.Diagnostics.Process]::Start($psi)
    if (-not $proc.WaitForExit(10000)) {
        $proc.Kill()
        Fail "Surface 3 (CLI --version): timed out"
    } else {
        $stdout = $proc.StandardOutput.ReadToEnd().Trim()
        if ($proc.ExitCode -ne 0) {
            Fail "Surface 3 (CLI --version): exited with code $($proc.ExitCode)"
        } elseif ($stdout -notmatch ("^scratchpad " + [regex]::Escape($cargoVersion) + "\+")) {
            Fail "Surface 3 (CLI --version): '$stdout' does not start with 'scratchpad $cargoVersion+'"
        } elseif ($ExpectedCommit -and ($stdout -notmatch [regex]::Escape("commit $ExpectedCommit"))) {
            Fail "Surface 3 (CLI --version): '$stdout' missing 'commit $ExpectedCommit'"
        } elseif ($RequireClean -and ($stdout -match '\.dirty\b' -or $stdout -match 'dirty=true')) {
            Fail "Surface 3 (CLI --version): release build must not be dirty ('$stdout')"
        } else {
            Pass "Surface 3 (CLI --version): $stdout"
        }
    }
}

# 4. Packaging metadata (Packager.toml matches Cargo.toml; built installer PE matches)
$packagerPath = Join-Path $RepoRoot "Packager.toml"
if (-not (Test-Path -LiteralPath $packagerPath)) {
    Fail "Surface 4 (Packager.toml): missing $packagerPath"
} else {
    $packager = Get-Content -Raw -Path $packagerPath
    if ($packager -notmatch '(?m)^\s*version\s*=\s*"([^"\r\n]+)"') {
        Fail "Surface 4 (Packager.toml): could not parse version"
    } else {
        $packagerVersion = $Matches[1]
        if ($packagerVersion -ne $cargoVersion) {
            Fail "Surface 4 (Packager.toml): version '$packagerVersion' != Cargo.toml '$cargoVersion'"
        } elseif ($packager -notmatch '(?m)^\s*template\s*=\s*"packaging/nsis/installer\.nsi"') {
            Fail "Surface 4 (Packager.toml): missing custom NSIS template reference"
        } else {
            Pass "Surface 4 (Packager.toml): version=$packagerVersion (NSIS/macOS/Linux config)"
        }
    }
}

if (-not [string]::IsNullOrWhiteSpace($InstallerPath)) {
    if (-not (Test-Path -LiteralPath $InstallerPath)) {
        Fail "Surface 4 (Installer PE): not found at $InstallerPath"
    } else {
        $ivi = [System.Diagnostics.FileVersionInfo]::GetVersionInfo((Resolve-Path -LiteralPath $InstallerPath).Path)
        $instProdVer = ($ivi.ProductVersion + "").Trim()
        $instBase = ($instProdVer -split '\+')[0]
        $instNumExpected = "$expectedCore.0"
        $instNumActual = "$($ivi.FileMajorPart).$($ivi.FileMinorPart).$($ivi.FileBuildPart).$($ivi.FilePrivatePart)"
        if ($instBase -ne $cargoVersion) {
            Fail "Surface 4 (Installer PE ProductVersion): '$instProdVer' != '$cargoVersion'"
        } elseif ($instNumActual -ne $instNumExpected) {
            Fail "Surface 4 (Installer PE numeric FILEVERSION): '$instNumActual' != '$instNumExpected'"
        } elseif ($RequireClean -and $instProdVer -match '\.dirty$') {
            Fail "Surface 4 (Installer PE ProductVersion): release installer must not be dirty ('$instProdVer')"
        } else {
            Pass "Surface 4 (Installer PE): ProductVersion=$instProdVer FileVersion=$instNumActual"
        }
    }
}

# 5. CHANGELOG.md top released section
$changelogPath = Join-Path $RepoRoot "CHANGELOG.md"
if (-not (Test-Path -LiteralPath $changelogPath)) {
    Fail "Surface 5 (CHANGELOG.md): missing $changelogPath"
} else {
    $lines = Get-Content -Path $changelogPath
    $headings = @($lines | Where-Object { $_ -match '^## \[([^\]]+)\]' } | ForEach-Object {
        if ($_ -match '^## \[([^\]]+)\]') { $Matches[1] }
    })
    if ($headings.Count -eq 0) {
        Fail "Surface 5 (CHANGELOG.md): no '## [version]' section found"
    } else {
        $topHeading = $headings[0]
        if ($topHeading -eq "Unreleased") {
            if ($AllowUnreleased -and $headings.Count -gt 1) {
                $topReleased = $headings[1]
            } else {
                Fail "Surface 5 (CHANGELOG.md): top section is [Unreleased], expected [$cargoVersion]"
                $topReleased = ""
            }
        } else {
            $topReleased = $topHeading
        }
        if ($topReleased -and $topReleased -ne $cargoVersion) {
            Fail "Surface 5 (CHANGELOG.md): top released section '[$topReleased]' != '[$cargoVersion]'"
        } elseif ($topReleased) {
            Pass "Surface 5 (CHANGELOG.md): [$topReleased]"
        }
    }
}

# 6. Git tag vX.Y.Z
$effectiveTag = $Tag
if ([string]::IsNullOrWhiteSpace($effectiveTag) -and $env:GITHUB_REF -and $env:GITHUB_REF.StartsWith("refs/tags/")) {
    $effectiveTag = $env:GITHUB_REF.Substring("refs/tags/".Length)
}
if (-not [string]::IsNullOrWhiteSpace($effectiveTag)) {
    $expectedTag = "v$cargoVersion"
    if ($effectiveTag -ne $expectedTag) {
        Fail "Surface 6 (Git tag): '$effectiveTag' != expected '$expectedTag'"
    } else {
        Pass "Surface 6 (Git tag): $effectiveTag"
    }
} else {
    Pass "Surface 6 (Git tag): skipped (no tag supplied)"
}

if ($failures.Count -gt 0) {
    Write-Host "`nVersion verification failed with $($failures.Count) mismatch(es)." -ForegroundColor Red
    exit 1
}
Write-Host "`nAll checked version surfaces match $cargoVersion." -ForegroundColor Green
