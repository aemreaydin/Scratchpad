<#
.SYNOPSIS
Flags changes to WAL_VERSION, SNAPSHOT_VERSION, SETTINGS_SCHEMA_VERSION, or
MANIFEST_SCHEMA_VERSION unless CHANGELOG.md records a matching migration note.
#>
[CmdletBinding()]
param(
    [string]$RepoRoot = "",
    [string]$BaseRef = ""
)

$ErrorActionPreference = "Stop"
if ([string]::IsNullOrWhiteSpace($RepoRoot)) {
    $RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
}

$targets = @(
    @{
        Name    = "WAL_VERSION"
        File    = "crates/scratchpad-storage/src/format.rs"
        Pattern = 'pub const WAL_VERSION:\s*u16\s*=\s*(\d+)\s*;'
    },
    @{
        Name    = "SNAPSHOT_VERSION"
        File    = "crates/scratchpad-storage/src/format.rs"
        Pattern = 'pub const SNAPSHOT_VERSION:\s*u16\s*=\s*(\d+)\s*;'
    },
    @{
        Name    = "SETTINGS_SCHEMA_VERSION"
        File    = "crates/scratchpad-storage/src/workspace_store.rs"
        Pattern = 'pub const SETTINGS_SCHEMA_VERSION:\s*u32\s*=\s*(\d+)\s*;'
    },
    @{
        Name    = "MANIFEST_SCHEMA_VERSION"
        File    = "crates/scratchpad-storage/src/workspace_store.rs"
        Pattern = 'pub const MANIFEST_SCHEMA_VERSION:\s*u32\s*=\s*(\d+)\s*;'
    }
)

function Get-SchemaValue([string]$Content, [string]$Pattern, [string]$Label) {
    if ($Content -match $Pattern) {
        return [int]$Matches[1]
    }
    throw "Could not find $Label in source content"
}

$baselinePath = Join-Path $RepoRoot "scripts\schema-versions.baseline.json"
$baseline = Get-Content -Raw -Path $baselinePath | ConvertFrom-Json

# Resolve optional git base ref for PR/push diff checks.
$useGitBase = $false
if (-not [string]::IsNullOrWhiteSpace($BaseRef)) {
    & git -C $RepoRoot rev-parse --verify --quiet $BaseRef | Out-Null
    if ($LASTEXITCODE -eq 0) {
        $useGitBase = $true
    }
}

$changed = [System.Collections.Generic.List[object]]::new()
foreach ($t in $targets) {
    $currentContent = Get-Content -Raw -Path (Join-Path $RepoRoot $t.File)
    $currentVal = Get-SchemaValue $currentContent $t.Pattern $t.Name

    $expectedVal = [int]$baseline.$($t.Name)
    if ($useGitBase) {
        $baseContent = (& git -C $RepoRoot show "${BaseRef}:$($t.File)" 2>$null) -join "`n"
        if ($LASTEXITCODE -eq 0 -and $baseContent) {
            $expectedVal = Get-SchemaValue $baseContent $t.Pattern $t.Name
        }
    }

    if ($currentVal -ne $expectedVal) {
        $changed.Add([pscustomobject]@{
            Name     = $t.Name
            Previous = $expectedVal
            Current  = $currentVal
        })
    } else {
        Write-Host "OK:   $($t.Name) = $currentVal (unchanged)" -ForegroundColor Green
    }
}

if ($changed.Count -eq 0) {
    Write-Host "Schema compatibility check passed (no schema version changes)." -ForegroundColor Green
    exit 0
}

$changelogPath = Join-Path $RepoRoot "CHANGELOG.md"
$changelog = Get-Content -Raw -Path $changelogPath
# Only inspect the top changelog section so historical migration notes don't mask a new bump.
$sectionMatches = [regex]::Matches($changelog, '(?m)^## \[[^\]]+\]')
$topSection = if ($sectionMatches.Count -ge 2) {
    $changelog.Substring($sectionMatches[0].Index, $sectionMatches[1].Index - $sectionMatches[0].Index)
} elseif ($sectionMatches.Count -eq 1) {
    $changelog.Substring($sectionMatches[0].Index)
} else {
    ""
}
$missingNotes = [System.Collections.Generic.List[string]]::new()

foreach ($c in $changed) {
    Write-Host "WARN: $($c.Name) changed ($($c.Previous) -> $($c.Current))" -ForegroundColor Yellow
    $hasMention = ($topSection -match [regex]::Escape($c.Name)) -and ($topSection -match '(?i)migrat')
    if (-not $hasMention) {
        $missingNotes.Add("$($c.Name) ($($c.Previous) -> $($c.Current))")
    }
}

if ($missingNotes.Count -gt 0) {
    Write-Host "FAIL: Schema version(s) changed without a matching migration note in CHANGELOG.md:" -ForegroundColor Red
    foreach ($m in $missingNotes) {
        Write-Host "  - $m" -ForegroundColor Red
    }
    Write-Host "Add a migration note mentioning each changed constant and 'migration' to CHANGELOG.md, and update scripts/schema-versions.baseline.json." -ForegroundColor Red
    exit 1
}

Write-Host "OK:   All changed schema versions have matching migration notes in CHANGELOG.md." -ForegroundColor Green
