<#
.SYNOPSIS
CI boundary guard enforcing:
1. scratchpad-core and scratchpad-storage remain 100% network-free.
2. Zero third-party HTTP/TLS crates exist in scratchpad-core, scratchpad-storage, or scratchpad-platform.
3. Direct std::net / WinHTTP / NSURLSession usage is confined to scratchpad-platform::update.
4. packaging/macos/Info.plist version matches Cargo.toml [workspace.package] version.
#>
[CmdletBinding()]
param(
    [string]$RepoRoot = "",
    [string]$CargoBin = "cargo"
)

$ErrorActionPreference = "Stop"
if ([string]::IsNullOrWhiteSpace($RepoRoot)) {
    $RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
}

$forbiddenCrates = @(
    "reqwest", "ureq", "hyper", "curl", "rustls", "ring", "tokio",
    "h2", "native-tls", "openssl", "winhttp", "mio", "socket2",
    "surf", "isahc", "attohttpc", "http", "http-body"
)

$failures = [System.Collections.Generic.List[string]]::new()
function Fail([string]$msg) {
    $script:failures.Add($msg)
    Write-Host "FAIL: $msg" -ForegroundColor Red
}
function Pass([string]$msg) {
    Write-Host "OK:   $msg" -ForegroundColor Green
}

foreach ($pkg in @("scratchpad-core", "scratchpad-storage", "scratchpad-platform")) {
    $tree = & $CargoBin tree -e normal -p $pkg --prefix none --offline 2>&1
    if ($LASTEXITCODE -ne 0) {
        $tree = & $CargoBin tree -e normal -p $pkg --prefix none 2>&1
    }
    if ($LASTEXITCODE -ne 0) {
        Fail "cargo tree failed for ${pkg}: $tree"
        continue
    }
    $found = @()
    foreach ($line in $tree) {
        $crateName = ($line -split '\s+')[0].Trim()
        if ($forbiddenCrates -contains $crateName) {
            $found += $crateName
        }
    }
    $unique = @($found | Sort-Object -Unique)
    if ($unique.Count -gt 0) {
        Fail "$pkg pulled forbidden network/HTTP/TLS crate(s): $($unique -join ', ')"
    } else {
        Pass "$pkg contains zero forbidden HTTP/TLS/network crates"
    }
}

# Scan source files outside scratchpad-platform/src/update/ for direct network API usage.
$scanRoots = @(
    "crates/scratchpad-core/src",
    "crates/scratchpad-storage/src",
    "crates/scratchpad-platform/src",
    "crates/scratchpad-app/src"
)
$netPattern = '\b(std::net::|TcpStream|UdpSocket|WinHttpOpen|WinHttpConnect|WinHttpSendRequest|NSURLSession|URLDownloadToFileW|CFNetwork)\b'
$leaks = @()
foreach ($rel in $scanRoots) {
    $dir = Join-Path $RepoRoot $rel
    if (-not (Test-Path -LiteralPath $dir)) { continue }
    Get-ChildItem -Path $dir -Filter "*.rs" -Recurse | ForEach-Object {
        $normPath = $_.FullName.Replace('\', '/')
        if ($normPath -match '/crates/scratchpad-platform/src/update/') { return }
        $lines = Get-Content -Path $_.FullName | Where-Object { $_ -notmatch '^\s*//' }
        $content = $lines -join "`n"
        if ($content -match $netPattern) {
            $leaks += $_.FullName.Substring($RepoRoot.Length).TrimStart('\', '/')
        }
    }
}
if ($leaks.Count -gt 0) {
    Fail "Direct network API usage outside scratchpad-platform::update: $($leaks -join ', ')"
} else {
    Pass "Direct network API usage isolated strictly to scratchpad-platform::update"
}

# Verify packaging/macos/Info.plist version matches Cargo.toml.
$cargoToml = Get-Content -Raw -Path (Join-Path $RepoRoot "Cargo.toml")
if ($cargoToml -match '(?ms)^\[workspace\.package\].*?^\s*version\s*=\s*"([^"\r\n]+)"') {
    $cargoVer = $Matches[1]
    $plistPath = Join-Path $RepoRoot "packaging/macos/Info.plist"
    $plistRaw = Get-Content -Raw -Path $plistPath
    $shortOk = $plistRaw -match "<key>CFBundleShortVersionString</key>\s*<string>$([regex]::Escape($cargoVer))</string>"
    $bundleOk = $plistRaw -match "<key>CFBundleVersion</key>\s*<string>$([regex]::Escape($cargoVer))</string>"
    if (-not ($shortOk -and $bundleOk)) {
        Fail "packaging/macos/Info.plist versions do not match Cargo.toml '$cargoVer'"
    } else {
        Pass "packaging/macos/Info.plist matches Cargo.toml ($cargoVer)"
    }
}

if ($failures.Count -gt 0) {
    Write-Host "`nNetwork isolation & metadata guard FAILED ($($failures.Count) issue(s))." -ForegroundColor Red
    exit 1
}
Write-Host "`nNetwork isolation & metadata guard PASSED." -ForegroundColor Green
