<#
.SYNOPSIS
Single CLI entrypoint for CI/CD release operations so workflow YAML stays thin and testable.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet("resolve-meta", "normalize-nsis", "package-portable", "write-sums", "verify-sums", "verify-draft-assets", "ui-guard")]
    [string]$Action,

    [string]$RepoRoot = "",
    [string]$DistDir = "dist",
    [string]$Version = "",
    [string]$TagName = "",
    [string]$InputDryRun = "true",
    [string]$GitHubOutput = "",
    [string[]]$SumFiles = @("SHA256SUMS.txt", "SHA256SUMS-macos.txt")
)

$ErrorActionPreference = "Stop"
if ([string]::IsNullOrWhiteSpace($RepoRoot)) {
    $RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
}
Import-Module (Join-Path $PSScriptRoot "lib/release-common.psm1") -Force

switch ($Action) {
    "ui-guard" {
        Test-UiTokenGuard $RepoRoot
        Write-Host "OK:   Single gpui-kit dependency and zero raw color literals outside theme tokens." -ForegroundColor Green
    }

    "resolve-meta" {
        $ver = Get-WorkspaceVersion $RepoRoot
        $sha = (& git -C $RepoRoot rev-parse HEAD).Trim().ToLowerInvariant()
        if ($LASTEXITCODE -ne 0 -or -not $sha) {
            throw "Failed to resolve HEAD commit SHA"
        }
        $isPrerelease = $ver.Contains('-')
        $isMasterPush = $env:GITHUB_EVENT_NAME -eq 'push' -and $env:GITHUB_REF -eq 'refs/heads/master'
        if (-not $isMasterPush -and $InputDryRun -eq 'false') {
            throw "workflow_dispatch only supports dry_run=true; merge develop into master to publish a release."
        }
        $lines = @(
            "version=$ver",
            "commit=$sha",
            "tag=v$ver",
            "is_prerelease=$($isPrerelease.ToString().ToLowerInvariant())",
            "should_publish=$($isMasterPush.ToString().ToLowerInvariant())"
        )
        if (-not [string]::IsNullOrWhiteSpace($GitHubOutput)) {
            Add-Content -LiteralPath $GitHubOutput -Value ($lines -join "`n") -Encoding utf8NoBOM
        } else {
            $lines | ForEach-Object { Write-Output $_ }
        }
    }

    "normalize-nsis" {
        if ([string]::IsNullOrWhiteSpace($Version)) { $Version = Get-WorkspaceVersion $RepoRoot }
        $assets = Get-ReleaseAssetNames $Version
        $resolvedDist = (Resolve-Path -LiteralPath $DistDir).Path
        $built = @(Get-ChildItem -LiteralPath $resolvedDist -Filter "*-setup.exe" | Sort-Object LastWriteTime -Descending)
        if ($built.Count -eq 0) {
            throw "cargo packager did not emit a *-setup.exe installer in $resolvedDist"
        }
        $canonical = Join-Path $resolvedDist $assets.SetupExe
        if ($built[0].FullName -ne $canonical) {
            Move-Item -LiteralPath $built[0].FullName -Destination $canonical -Force
        }
        Write-Host "OK:   Normalized NSIS installer to $($assets.SetupExe)" -ForegroundColor Green
    }

    "package-portable" {
        if ([string]::IsNullOrWhiteSpace($Version)) { $Version = Get-WorkspaceVersion $RepoRoot }
        $assets = Get-ReleaseAssetNames $Version
        $resolvedDist = (Resolve-Path -LiteralPath $DistDir).Path
        $stageDir = Join-Path $resolvedDist "portable-stage"
        if (Test-Path -LiteralPath $stageDir) {
            Remove-Item -LiteralPath $stageDir -Recurse -Force
        }
        New-Item -ItemType Directory -Path $stageDir -Force | Out-Null
        try {
            Copy-Item -LiteralPath (Join-Path $RepoRoot "target/release/scratchpad.exe") -Destination $stageDir
            Copy-Item -LiteralPath (Join-Path $RepoRoot "CHANGELOG.md") -Destination $stageDir
            $zipPath = Join-Path $resolvedDist $assets.PortableZip
            Compress-Archive -Path (Join-Path $stageDir "*") -DestinationPath $zipPath -Force
        } finally {
            if (Test-Path -LiteralPath $stageDir) {
                Remove-Item -LiteralPath $stageDir -Recurse -Force
            }
        }
        Copy-Item -LiteralPath (Join-Path $RepoRoot "target/release/scratchpad.pdb") -Destination (Join-Path $resolvedDist $assets.Pdb) -Force

        $sections = Get-ChangelogSections $RepoRoot
        if ($sections.Count -eq 0) {
            throw "CHANGELOG.md contains no '## [version]' sections"
        }
        $top = $sections[0]
        if ($top.Version -ne $Version) {
            throw "CHANGELOG.md top section is '[$($top.Version)]', expected '[$Version]'"
        }
        [System.IO.File]::WriteAllText(
            (Join-Path $resolvedDist "RELEASE_NOTES.md"),
            $top.Raw + "`n",
            [System.Text.UTF8Encoding]::new($false)
        )
        Write-Host "OK:   Packaged $($assets.PortableZip), $($assets.Pdb), and RELEASE_NOTES.md" -ForegroundColor Green
    }

    "write-sums" {
        $out = Write-Sha256Sums $DistDir
        Get-Content -LiteralPath $out
    }

    "verify-sums" {
        Test-Sha256Sums $DistDir $SumFiles
        $macSums = Join-Path (Resolve-Path -LiteralPath $DistDir).Path "SHA256SUMS-macos.txt"
        if (Test-Path -LiteralPath $macSums) {
            Remove-Item -LiteralPath $macSums -Force
        }
        Write-Host "OK:   Verified SHA-256 sums for all downloaded artifacts." -ForegroundColor Green
    }

    "verify-draft-assets" {
        if ([string]::IsNullOrWhiteSpace($Version)) { $Version = Get-WorkspaceVersion $RepoRoot }
        if ([string]::IsNullOrWhiteSpace($TagName)) { $TagName = "v$Version" }
        $assets = Get-ReleaseAssetNames $Version
        $published = @(& gh release view $TagName --json assets --jq '.assets[].name')
        if ($LASTEXITCODE -ne 0) {
            throw "Failed to inspect draft release '$TagName'"
        }
        foreach ($r in $assets.Required) {
            if ($published -notcontains $r) {
                throw "Refusing to publish draft release '$TagName': missing asset '$r'"
            }
        }
        & gh release edit $TagName --draft=false
        if ($LASTEXITCODE -ne 0) {
            throw "Failed to flip draft release '$TagName' to published."
        }
        Write-Host "OK:   Published release '$TagName' with all $($assets.Required.Count) required assets." -ForegroundColor Green
    }
}
