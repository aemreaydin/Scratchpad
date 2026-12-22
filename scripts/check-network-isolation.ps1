<#
.SYNOPSIS
CI guard enforcing:
1. Zero third-party HTTP/TLS/network crates across all workspace crates (normal and build deps).
2. Direct std::net / WinHTTP / WinINet / NSURLSession / socket usage is confined to scratchpad-platform::update.
#>
[CmdletBinding()]
param(
    [string]$RepoRoot = "",
    [string]$CargoBin = "cargo",
    [switch]$AllowOnline
)

$ErrorActionPreference = "Stop"
if ([string]::IsNullOrWhiteSpace($RepoRoot)) {
    $RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
}
Import-Module (Join-Path $PSScriptRoot "lib/release-common.psm1") -Force

$forbiddenCrates = @(
    "reqwest", "ureq", "hyper", "hyper-util", "curl", "curl-sys", "libcurl",
    "rustls", "rustls-webpki", "ring", "aws-lc-rs", "boring", "tokio",
    "h2", "native-tls", "openssl", "openssl-sys", "schannel", "security-framework",
    "winhttp", "wininet", "mio", "socket2", "quinn", "tungstenite",
    "async-net", "minreq", "ehttp", "surf", "isahc", "attohttpc", "http", "http-body"
)

$failures = [System.Collections.Generic.List[string]]::new()
function Fail([string]$msg) {
    $script:failures.Add($msg)
    Write-Host "FAIL: $msg" -ForegroundColor Red
}
function Pass([string]$msg) {
    Write-Host "OK:   $msg" -ForegroundColor Green
}

# gpui-kit pulls smol/gpui_http_client/notify transitively (async-net, http, http-body, mio on Linux);
# keep strict zero-network checks on core/storage/platform and block all real HTTP/TLS clients workspace-wide.
$appAllowedTransitive = @("async-net", "http", "http-body", "mio")

foreach ($pkg in (Get-WorkspaceCrates $RepoRoot)) {
    $treeArgs = @("tree", "-e", "normal,build", "-p", $pkg, "--prefix", "none")
    if (-not $AllowOnline) {
        $treeArgs += "--offline"
    }
    $tree = & $CargoBin @treeArgs 2>&1
    if ($LASTEXITCODE -ne 0) {
        Fail "cargo tree failed for ${pkg} (pass -AllowOnline only for local uncached runs): $tree"
        continue
    }
    $found = @()
    foreach ($line in $tree) {
        $crateName = ($line -split '\s+')[0].Trim()
        if ($forbiddenCrates -contains $crateName) {
            if ($pkg -eq "scratchpad-app" -and $appAllowedTransitive -contains $crateName) {
                continue
            }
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

# Scan crate source, build.rs, and tests outside scratchpad-platform/src/update/ for direct network usage.
$scanTargets = @()
foreach ($dirName in @("scratchpad-core", "scratchpad-storage", "scratchpad-platform", "scratchpad-app")) {
    foreach ($sub in @("src", "tests", "examples")) {
        $candidate = Join-Path $RepoRoot "crates/$dirName/$sub"
        if (Test-Path -LiteralPath $candidate) {
            $scanTargets += $candidate
        }
    }
    $buildRs = Join-Path $RepoRoot "crates/$dirName/build.rs"
    if (Test-Path -LiteralPath $buildRs) {
        $scanTargets += $buildRs
    }
}

$netPattern = '\b(std::net\b|TcpStream|UdpSocket|WinHttpOpen|WinHttpOpenRequest|WinHttpConnect|WinHttpSendRequest|WinHttpReceiveResponse|WinHttpReadData|WinHttpWriteData|WinHttpQueryHeaders|InternetOpenW|InternetOpenUrlW|URLDownloadToFileW|URLOpenBlockingStreamW|WSASocket|NSURLSession|NSURLConnection|NWConnection|CFNetwork|CFReadStreamCreateForHTTPRequest)\b'
$leaks = [System.Collections.Generic.List[string]]::new()
foreach ($target in $scanTargets) {
    $files = if (Test-Path -LiteralPath $target -PathType Leaf) {
        @(Get-Item -LiteralPath $target)
    } else {
        @(Get-ChildItem -LiteralPath $target -Filter "*.rs" -Recurse)
    }
    foreach ($file in $files) {
        $normPath = $file.FullName.Replace('\', '/')
        if ($normPath -match '/crates/scratchpad-platform/(src/update/|tests/update_fault_injection\.rs$)') { continue }
        $raw = Get-Content -Raw -LiteralPath $file.FullName
        $stripped = [regex]::Replace($raw, '(?s)/\*.*?\*/', '')
        $stripped = ($stripped -split "`r?`n" | Where-Object { $_ -notmatch '^\s*//' }) -join "`n"
        if ($stripped -match $netPattern) {
            $leaks.Add($file.FullName.Substring($RepoRoot.Length).TrimStart('\', '/'))
        }
    }
}
if ($leaks.Count -gt 0) {
    Fail "Direct network usage outside scratchpad-platform::update: $($leaks -join ', ')"
} else {
    Pass "Direct network usage isolated strictly to scratchpad-platform::update"
}

if ($failures.Count -gt 0) {
    Write-Host "`nNetwork isolation guard FAILED ($($failures.Count) issue(s))." -ForegroundColor Red
    exit 1
}
Write-Host "`nNetwork isolation guard PASSED." -ForegroundColor Green
