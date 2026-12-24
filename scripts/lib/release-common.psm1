Set-StrictMode -Version Latest

function Get-WorkspaceCargoToml([string]$RepoRoot) {
    $path = Join-Path $RepoRoot "Cargo.toml"
    if (-not (Test-Path -LiteralPath $path)) {
        throw "Missing Cargo.toml at $path"
    }
    return Get-Content -Raw -LiteralPath $path
}

function Get-WorkspaceVersion([string]$RepoRoot) {
    $cargoToml = Get-WorkspaceCargoToml $RepoRoot
    if ($cargoToml -notmatch '(?ms)^\[workspace\.package\].*?^\s*version\s*=\s*"([^"\r\n]+)"') {
        throw "Could not parse [workspace.package] version from Cargo.toml"
    }
    return $Matches[1]
}

function Get-WorkspaceCrates([string]$RepoRoot) {
    $cargoToml = Get-WorkspaceCargoToml $RepoRoot
    if ($cargoToml -notmatch '(?ms)^\[workspace\].*?^members\s*=\s*\[(.*?)\]') {
        throw "Could not parse [workspace].members from Cargo.toml"
    }
    $crates = [System.Collections.Generic.List[string]]::new()
    foreach ($m in [regex]::Matches($Matches[1], '"([^"]+)"')) {
        $memberCargo = Join-Path $RepoRoot (Join-Path $m.Groups[1].Value "Cargo.toml")
        if (Test-Path -LiteralPath $memberCargo) {
            $raw = Get-Content -Raw -LiteralPath $memberCargo
            if ($raw -match '(?ms)^\[package\].*?^\s*name\s*=\s*"([^"\r\n]+)"') {
                $crates.Add($Matches[1])
            }
        }
    }
    if ($crates.Count -eq 0) {
        throw "No workspace crates resolved from Cargo.toml"
    }
    return @($crates)
}

function ConvertTo-SemVer([string]$Raw) {
    if ([string]::IsNullOrWhiteSpace($Raw)) {
        return $null
    }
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
        $x = $ap[$i]
        $y = $bp[$i]
        $xNum = $x -match '^\d+$'
        $yNum = $y -match '^\d+$'
        if ($xNum -and $yNum) {
            $xn = [int64]$x
            $yn = [int64]$y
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

function Get-ReleaseAssetNames([string]$Version) {
    return [pscustomobject]@{
        SetupExe  = "Scratchpad-$Version-windows-x86_64-setup.exe"
        PortableZip = "Scratchpad-$Version-windows-x86_64-portable.zip"
        MacDmg    = "Scratchpad-$Version-macos-arm64.dmg"
        Pdb       = "scratchpad-$Version-windows-x86_64.pdb"
        Manifest  = "update-manifest.json"
        Signature = "update-manifest.json.sig"
        Checksums = "SHA256SUMS.txt"
        Required  = @(
            "Scratchpad-$Version-windows-x86_64-setup.exe",
            "Scratchpad-$Version-windows-x86_64-portable.zip",
            "Scratchpad-$Version-macos-arm64.dmg",
            "scratchpad-$Version-windows-x86_64.pdb",
            "update-manifest.json",
            "update-manifest.json.sig",
            "SHA256SUMS.txt"
        )
    }
}

function Get-ChangelogSections([string]$RepoRoot) {
    $path = Join-Path $RepoRoot "CHANGELOG.md"
    if (-not (Test-Path -LiteralPath $path)) {
        return @()
    }
    $raw = Get-Content -Raw -LiteralPath $path
    $matches = [regex]::Matches($raw, '(?m)^## \[([^\]]+)\]')
    $sections = [System.Collections.Generic.List[object]]::new()
    for ($i = 0; $i -lt $matches.Count; $i++) {
        $start = $matches[$i].Index
        $bodyStart = $start + $matches[$i].Length
        $end = if ($i + 1 -lt $matches.Count) { $matches[$i + 1].Index } else { $raw.Length }
        $body = ($raw.Substring($bodyStart, $end - $bodyStart) -replace '(?m)^ - \d{4}-\d{2}-\d{2}\s*$', '').Trim()
        $sections.Add([pscustomobject]@{
            Version = $matches[$i].Groups[1].Value
            Raw     = $raw.Substring($start, $end - $start).Trim()
            Body    = $body
        })
    }
    return @($sections)
}

function Test-InfoPlistVersion([string]$RepoRoot, [string]$ExpectedVersion) {
    $plistPath = Join-Path $RepoRoot "packaging/macos/Info.plist"
    if (-not (Test-Path -LiteralPath $plistPath)) {
        return [pscustomobject]@{ Ok = $false; Message = "Missing packaging/macos/Info.plist" }
    }
    $plistRaw = Get-Content -Raw -LiteralPath $plistPath
    $escaped = [regex]::Escape($ExpectedVersion)
    $shortOk = $plistRaw -match "<key>CFBundleShortVersionString</key>\s*<string>$escaped</string>"
    $bundleOk = $plistRaw -match "<key>CFBundleVersion</key>\s*<string>$escaped</string>"
    if (-not ($shortOk -and $bundleOk)) {
        return [pscustomobject]@{ Ok = $false; Message = "packaging/macos/Info.plist versions do not match Cargo.toml '$ExpectedVersion'" }
    }
    return [pscustomobject]@{ Ok = $true; Message = "packaging/macos/Info.plist matches $ExpectedVersion" }
}

function Write-Sha256Sums([string]$DistDir, [string]$OutFile = "SHA256SUMS.txt") {
    $resolved = (Resolve-Path -LiteralPath $DistDir).Path
    $files = Get-ChildItem -LiteralPath $resolved -File |
        Where-Object { $_.Name -ne "SHA256SUMS.txt" -and $_.Name -ne "SHA256SUMS-macos.txt" -and $_.Name -ne "RELEASE_NOTES.md" } |
        Sort-Object Name
    $lines = foreach ($f in $files) {
        $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $f.FullName).Hash.ToLowerInvariant()
        "$hash  $($f.Name)"
    }
    $outPath = Join-Path $resolved $OutFile
    [System.IO.File]::WriteAllLines($outPath, @($lines), [System.Text.UTF8Encoding]::new($false))
    return $outPath
}

function Test-Sha256Sums([string]$DistDir, [string[]]$SumFiles) {
    $resolved = (Resolve-Path -LiteralPath $DistDir).Path
    $lines = @()
    foreach ($name in $SumFiles) {
        $p = Join-Path $resolved $name
        if (-not (Test-Path -LiteralPath $p)) {
            throw "Missing checksum file: $p"
        }
        $lines += @(Get-Content -LiteralPath $p | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
    }
    foreach ($line in $lines) {
        if ($line -match '^([0-9a-f]{64})  (.+)$') {
            $expected = $Matches[1]
            $file = Join-Path $resolved $Matches[2]
            if (-not (Test-Path -LiteralPath $file)) {
                throw "Missing artifact listed in checksum file: $file"
            }
            $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash.ToLowerInvariant()
            if ($actual -ne $expected) {
                throw "SHA-256 mismatch for $file (expected $expected, got $actual)"
            }
        } else {
            throw "Malformed line in checksum file: $line"
        }
    }
}

function Get-TrustedManifestKeys([string]$RepoRoot) {
    $manifestRs = Join-Path $RepoRoot "crates/scratchpad-platform/src/update/manifest.rs"
    if (-not (Test-Path -LiteralPath $manifestRs)) {
        throw "Missing manifest trust anchor source: $manifestRs"
    }
    $raw = Get-Content -Raw -LiteralPath $manifestRs
    if ($raw -notmatch '(?ms)pub const TRUSTED_MANIFEST_KEYS:\s*&\[TrustedManifestKey\]\s*=\s*&\[(.*?)\];') {
        throw "Could not parse TRUSTED_MANIFEST_KEYS from $manifestRs"
    }
    $block = $Matches[1]
    $keys = [System.Collections.Generic.List[object]]::new()
    foreach ($entry in [regex]::Matches($block, '(?ms)TrustedManifestKey\s*\{(.*?)\}')) {
        $body = $entry.Groups[1].Value
        if ($body -notmatch 'key_id:\s*"([^"]+)"') { continue }
        $keyId = $Matches[1]
        if ($body -notmatch '(?ms)pubkey_p256_xy:\s*\[(.*?)\]') { continue }
        $bytes = [System.Collections.Generic.List[byte]]::new()
        foreach ($b in [regex]::Matches($Matches[1], '0x([0-9a-fA-F]{2})')) {
            $bytes.Add([Convert]::ToByte($b.Groups[1].Value, 16))
        }
        $status = if ($body -match 'status:\s*KeyStatus::(\w+)') { $Matches[1] } else { "Unknown" }
        if ($bytes.Count -ne 64) {
            throw "TRUSTED_MANIFEST_KEYS entry '$keyId' expected 64 bytes, got $($bytes.Count)"
        }
        $keys.Add([pscustomobject]@{
            KeyId     = $keyId
            PubXy     = $bytes.ToArray()
            Status    = $status
        })
    }
    if ($keys.Count -eq 0) {
        throw "No entries parsed from TRUSTED_MANIFEST_KEYS in $manifestRs"
    }
    return @($keys)
}

function Find-WindowsSdkTool([string]$ToolName) {
    $kitCandidates = @(
        Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin\*\x64\$ToolName" -ErrorAction SilentlyContinue |
            Sort-Object {
                $seg = $_.Directory.Parent.Name
                $v = [version]"0.0.0.0"
                if ([version]::TryParse($seg, [ref]$v)) { $v } else { [version]"0.0.0.0" }
            }
    )
    if ($kitCandidates.Count -gt 0) {
        return $kitCandidates[-1].FullName
    }
    $cmd = Get-Command $ToolName -ErrorAction SilentlyContinue
    if ($cmd) {
        return $cmd.Source
    }
    return $null
}

function Test-UiTokenGuard([string]$RepoRoot) {
    $appCargoPath = Join-Path $RepoRoot "crates/scratchpad-app/Cargo.toml"
    $appCargo = Get-Content -Raw -LiteralPath $appCargoPath
    if ($appCargo -match '(?m)^(gpui|gpui_platform)\s*=') {
        throw "crates/scratchpad-app/Cargo.toml must depend on gpui-kit alone, not gpui or gpui_platform directly."
    }
    $allowed = @("theme.rs", "theme_catalog.rs", "theme_color.rs")
    $violations = [System.Collections.Generic.List[string]]::new()
    $srcDir = Join-Path $RepoRoot "crates/scratchpad-app/src"
    foreach ($file in Get-ChildItem -LiteralPath $srcDir -Filter "*.rs" -Recurse) {
        if ($allowed -contains $file.Name) { continue }
        $lines = Get-Content -LiteralPath $file.FullName
        for ($i = 0; $i -lt $lines.Count; $i++) {
            $line = $lines[$i]
            if ($line -match '\b(rgb|rgba|hsla)\s*\(' -or $line -match '#[0-9a-fA-F]{3,8}\b') {
                $rel = $file.FullName.Substring($srcDir.Length).TrimStart('\', '/')
                $violations.Add("${rel}:$($i + 1): $line")
            }
        }
    }
    if ($violations.Count -gt 0) {
        throw "Raw color literals found outside theme token definitions:`n$($violations -join "`n")"
    }
}

Export-ModuleMember -Function @(
    "Get-WorkspaceCargoToml",
    "Get-WorkspaceVersion",
    "Get-WorkspaceCrates",
    "ConvertTo-SemVer",
    "Compare-SemVer",
    "Get-ReleaseAssetNames",
    "Get-ChangelogSections",
    "Test-InfoPlistVersion",
    "Write-Sha256Sums",
    "Test-Sha256Sums",
    "Get-TrustedManifestKeys",
    "Find-WindowsSdkTool",
    "Test-UiTokenGuard"
)
