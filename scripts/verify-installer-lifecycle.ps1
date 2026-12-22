<#
.SYNOPSIS
End-to-end Windows installer lifecycle verification harness:
1. Fresh silent install
2. Verify PE GUI subsystem (no console flash)
3. Launch --start-hidden and confirm SingleInstanceGuard mutex is active
4. Seed workspace data in %LOCALAPPDATA%\Scratchpad and enable HKCU\...\Run\Scratchpad
5. In-place silent upgrade while the app is running
6. Confirm notes preserved, PE FileVersion and --version match tag/Cargo.toml, quoted Run entry intact
7. Silent uninstall
8. Confirm binaries, shortcuts, Start Menu entry, and HKCU\...\Run\Scratchpad are gone while user notes survive
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$InstallerPath,
    [Parameter(Mandatory = $true)]
    [string]$ExpectedVersion,
    [string]$ExpectedCommit = "",
    [string]$OldInstallerPath = "",
    [string]$OldVersion = "",
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "Programs\Scratchpad"),
    [string]$DataDir = (Join-Path $env:LOCALAPPDATA "Scratchpad"),
    [switch]$EmitStateDiff
)

$ErrorActionPreference = "Stop"

Add-Type -TypeDefinition @"
using System;
using System.Threading;
public static class MutexProbe {
    public static bool Exists(string name) {
        try {
            using (var m = Mutex.OpenExisting(name)) {
                return true;
            }
        } catch (WaitHandleCannotBeOpenedException) {
            return false;
        }
    }
}
"@

function Get-PeSubsystem([string]$ExePath) {
    $fs = [System.IO.File]::OpenRead($ExePath)
    $br = [System.IO.BinaryReader]::new($fs)
    try {
        $fs.Seek(0x3C, [System.IO.SeekOrigin]::Begin) | Out-Null
        $peOffset = $br.ReadInt32()
        $fs.Seek($peOffset + 24 + 68, [System.IO.SeekOrigin]::Begin) | Out-Null
        return $br.ReadUInt16()
    }
    finally {
        $br.Dispose()
        $fs.Dispose()
    }
}

function Get-OsSnapshot([string]$AppDir, [string]$UserDir) {
    $appFiles = if (Test-Path $AppDir) {
        @(Get-ChildItem -Path $AppDir -Recurse -File | ForEach-Object { $_.FullName.Substring($AppDir.Length).TrimStart('\') } | Sort-Object)
    } else { @() }
    $userFiles = if (Test-Path $UserDir) {
        @(Get-ChildItem -Path $UserDir -Recurse -File | ForEach-Object { $_.FullName.Substring($UserDir.Length).TrimStart('\') } | Sort-Object)
    } else { @() }
    $runVal = (Get-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "Scratchpad" -ErrorAction SilentlyContinue).Scratchpad
    $startMenu = Test-Path (Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\Scratchpad\Scratchpad.lnk")
    $desktop = Test-Path (Join-Path ([Environment]::GetFolderPath("Desktop")) "Scratchpad.lnk")
    return [pscustomobject]@{
        AppFiles  = $appFiles
        UserFiles = $userFiles
        RunValue  = $runVal
        StartMenu = $startMenu
        Desktop   = $desktop
    }
}

function Assert([bool]$Cond, [string]$Message) {
    if (-not $Cond) {
        throw "ASSERTION FAILED: $Message"
    }
    Write-Host "OK:   $Message" -ForegroundColor Green
}

function Invoke-InstallerWithTimeout([string]$FilePath, [string[]]$ArgumentList, [int]$TimeoutSeconds, [string]$Label) {
    Write-Host "[$(Get-Date -Format 'HH:mm:ss')] Starting: $Label ($FilePath $($ArgumentList -join ' '))"
    $proc = Start-Process -FilePath $FilePath -ArgumentList $ArgumentList -PassThru
    if (-not $proc.WaitForExit($TimeoutSeconds * 1000)) {
        $procs = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -match 'scratchpad|setup|uninstall' } | Select-Object ProcessName, Id, MainWindowTitle
        Write-Host "TIMEOUT after ${TimeoutSeconds}s during: $Label" -ForegroundColor Red
        Write-Host "Mutex active: $([MutexProbe]::Exists($script:mutexName))" -ForegroundColor Red
        if ($procs) { $procs | Format-Table -AutoSize | Out-String | Write-Host }
        try { $proc.Kill() } catch {}
        throw "TIMED OUT after ${TimeoutSeconds}s during: $Label"
    }
    return $proc.ExitCode
}

$mutexName = "Local\Scratchpad.InstantWidget.SingleInstance.v1"
$uninstallRegPath = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Scratchpad"
$exePath = Join-Path $InstallDir "scratchpad.exe"
$uninstPath = Join-Path $InstallDir "uninstall.exe"
$startMenuLnk = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\Scratchpad\Scratchpad.lnk"
$desktopLnk = Join-Path ([Environment]::GetFolderPath("Desktop")) "Scratchpad.lnk"
$resolvedInstaller = (Resolve-Path -LiteralPath $InstallerPath).Path
$backupDir = $null
$staleInstaller = $null
$walSeedPath = $null
$walSeedBytes = $null
$preRunValue = (Get-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "Scratchpad" -ErrorAction SilentlyContinue).Scratchpad

try {
    # Ensure clean starting state without destroying pre-existing user data.
    if ([MutexProbe]::Exists($mutexName) -and (Test-Path $exePath)) {
        & $exePath --quit | Out-Null
        Start-Sleep -Milliseconds 500
    }
    if (Test-Path $DataDir) {
        $backupDir = Join-Path ([System.IO.Path]::GetTempPath()) ("scratchpad-data-backup-" + [Guid]::NewGuid().ToString("N"))
        Copy-Item -Path $DataDir -Destination $backupDir -Recurse -Force
    }

    $snapBefore = Get-OsSnapshot $InstallDir $DataDir

    # 1. Fresh silent install (N-1 installer if provided, otherwise target installer)
    $seedInstaller = if (-not [string]::IsNullOrWhiteSpace($OldInstallerPath)) {
        (Resolve-Path -LiteralPath $OldInstallerPath).Path
    } else {
        $resolvedInstaller
    }
    $installLabel = if (-not [string]::IsNullOrWhiteSpace($OldVersion)) {
        "Fresh silent install (N-1 baseline $OldVersion)"
    } else {
        "Fresh silent install"
    }
    $rc1 = Invoke-InstallerWithTimeout $seedInstaller @("/S", "/DESKTOP=1") 60 $installLabel
    Assert ($rc1 -eq 0) "Fresh silent install exited 0 (got $rc1)"
    Assert (Test-Path -LiteralPath $exePath) "Installed binary exists at $exePath"
    Assert (Test-Path -LiteralPath $uninstPath) "Uninstaller exists at $uninstPath"
    Assert (Test-Path -LiteralPath $startMenuLnk) "Start Menu shortcut created"
    Assert (Test-Path -LiteralPath $desktopLnk) "Desktop shortcut created"
    Assert (Test-Path -LiteralPath $uninstallRegPath) "Uninstall registry key created"

    # 2. PE GUI subsystem check (2 = IMAGE_SUBSYSTEM_WINDOWS_GUI, no console flash)
    $subsystem = Get-PeSubsystem $exePath
    Assert ($subsystem -eq 2) "Installed exe PE subsystem is WINDOWS_GUI (2), got $subsystem"

    # 3. Seed workspace data + WAL sentinel + meta.md (with pre-update state) + stale staged installer
    New-Item -ItemType Directory -Path $DataDir -Force | Out-Null
    $seedPath = Join-Path $DataDir "lifecycle-sentinel.md"
    $seedContent = "Scratchpad upgrade sentinel — preserve every byte 🚀`nversion=$ExpectedVersion`n"
    [System.IO.File]::WriteAllText($seedPath, $seedContent, [System.Text.UTF8Encoding]::new($false))
    $walSeedPath = Join-Path $DataDir "lifecycle-sentinel.wal"
    $walSeedBytes = [System.Text.Encoding]::UTF8.GetBytes("SPWL_LIFECYCLE_SENTINEL_V1")
    [System.IO.File]::WriteAllBytes($walSeedPath, $walSeedBytes)

    $seededFromVer = if (-not [string]::IsNullOrWhiteSpace($OldVersion)) { $OldVersion } else { "0.0.1" }
    $seedMetaJson = @{
        active_tab_id = "tab-1"
        pinned = $true
        window_width = 640.0
        window_height = 480.0
        last_run_version = $seededFromVer
        pending_update_handoff = @{
            from_version = $seededFromVer
            target_version = $ExpectedVersion
            popup_visible = $false
            settings_open = $false
        }
        settings = @{
            version = 2
            font_size = 16.0
            auto_check_updates = $false
            skipped_update_version = $ExpectedVersion
            last_seen_manifest_seq = 17
            last_seen_manifest_timestamp = 1760000000
        }
    } | ConvertTo-Json -Compress -Depth 4
    [System.IO.File]::WriteAllText((Join-Path $DataDir "meta.md"), $seedMetaJson, [System.Text.UTF8Encoding]::new($false))

    $stagingDir = Join-Path $env:LOCALAPPDATA "Scratchpad-Updates"
    New-Item -ItemType Directory -Path $stagingDir -Force | Out-Null
    $staleInstaller = Join-Path $stagingDir "Scratchpad-0.0.1-windows-x86_64-setup.exe"
    [System.IO.File]::WriteAllBytes($staleInstaller, [byte[]](0x4D, 0x5A, 0x90, 0x00))

    $expectedRunCmd = "`"$exePath`" --start-hidden"
    New-Item -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Force | Out-Null
    Set-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "Scratchpad" -Value $expectedRunCmd

    # 4. Launch --start-hidden and confirm SingleInstanceGuard mutex is active (no console window)
    $appProc = Start-Process -FilePath $exePath -ArgumentList "--start-hidden" -PassThru
    $active = $false
    for ($i = 0; $i -lt 50; $i++) {
        if ([MutexProbe]::Exists($mutexName)) { $active = $true; break }
        Start-Sleep -Milliseconds 100
    }
    Assert $active "SingleInstanceGuard mutex '$mutexName' active after --start-hidden launch"
    Assert ($appProc.MainWindowHandle -eq [IntPtr]::Zero) "No console/main window allocated for --start-hidden"

    # 5. In-place silent upgrade while the app is running
    $snapPreUpgrade = Get-OsSnapshot $InstallDir $DataDir
    $rc2 = Invoke-InstallerWithTimeout $resolvedInstaller @("/S") 60 "In-place silent upgrade while running"
    Assert ($rc2 -eq 0) "In-place silent upgrade while running exited 0 (got $rc2)"

    # Wait briefly for installer-triggered relaunch and verify mutex comes back.
    $relaunched = $false
    for ($i = 0; $i -lt 50; $i++) {
        if ([MutexProbe]::Exists($mutexName)) { $relaunched = $true; break }
        Start-Sleep -Milliseconds 100
    }
    Assert $relaunched "Scratchpad relaunched with active mutex after silent upgrade"
    Assert ([System.IO.File]::ReadAllText($seedPath, [System.Text.UTF8Encoding]::new($false)) -eq $seedContent) "Seeded user data preserved byte-for-byte across upgrade"
    if ($null -ne $walSeedBytes) {
        $walAfter = [System.IO.File]::ReadAllBytes($walSeedPath)
        Assert (([System.Linq.Enumerable]::SequenceEqual($walSeedBytes, $walAfter))) "Seeded WAL sentinel preserved byte-for-byte across upgrade"
    }

    # Verify post-update metadata reconciliation & staging cleanup after brief background settle.
    Start-Sleep -Milliseconds 600
    $metaPath = Join-Path $DataDir "meta.md"
    Assert (Test-Path -LiteralPath $metaPath) "Post-upgrade meta.md exists at $metaPath"
    $metaRaw = [System.IO.File]::ReadAllText($metaPath, [System.Text.UTF8Encoding]::new($false))
    $jsonStart = $metaRaw.IndexOf('{')
    $jsonLine = if ($metaRaw.StartsWith("---`n")) {
        $close = $metaRaw.IndexOf("`n---`n")
        if ($close -ge 0) { $metaRaw.Substring($close + 5) } else { $metaRaw }
    } elseif ($jsonStart -ge 0) {
        $metaRaw.Substring($jsonStart)
    } else {
        ""
    }
    Assert (-not [string]::IsNullOrWhiteSpace($jsonLine)) "Post-upgrade meta.md contains parseable JSON payload"
    $metaObj = $jsonLine | ConvertFrom-Json
    Assert ($metaObj.pinned -eq $true) "Pinned state preserved across upgrade"
    Assert ([double]$metaObj.window_width -eq 640.0 -and [double]$metaObj.window_height -eq 480.0) "Window dimensions preserved across upgrade"
    Assert ([double]$metaObj.settings.font_size -eq 16.0) "Font size setting preserved across upgrade"
    Assert ($metaObj.settings.last_seen_manifest_seq -eq 17) "Anti-rollback manifest seq preserved across upgrade"
    Assert ($metaObj.last_run_version -eq $ExpectedVersion) "Post-upgrade last_run_version updated to '$ExpectedVersion'"
    Assert ($null -eq $metaObj.pending_update_handoff) "Post-upgrade pending_update_handoff consumed and cleared"
    Assert ($null -eq $metaObj.settings.skipped_update_version) "Obsolete skipped_update_version cleared after upgrade"
    Assert ($metaObj.pending_update_notice_version -eq $ExpectedVersion) "One-shot pending_update_notice_version armed for '$ExpectedVersion'"
    Assert (-not (Test-Path -LiteralPath $staleInstaller)) "Stale staged installer cleaned up after upgrade"

    # 6. Confirm PE FileVersion, --version, and quoted Run entry match
    $vi = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($exePath)
    $peBase = ($vi.FileVersion -split '\+')[0]
    Assert ($peBase -eq $ExpectedVersion) "Post-upgrade PE FileVersion base '$peBase' matches '$ExpectedVersion'"
    if ($ExpectedCommit) {
        $shortSha = $ExpectedCommit.Substring(0, [Math]::Min(7, $ExpectedCommit.Length))
        Assert ($vi.FileVersion -match [regex]::Escape($shortSha)) "Post-upgrade PE FileVersion '$($vi.FileVersion)' includes short commit '$shortSha'"
    }

    $psi = [System.Diagnostics.ProcessStartInfo]::new()
    $psi.FileName = $exePath
    $psi.Arguments = "--version"
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.CreateNoWindow = $true
    $vp = [System.Diagnostics.Process]::Start($psi)
    if (-not $vp.WaitForExit(10000)) {
        try { $vp.Kill() } catch {}
        throw "ASSERTION FAILED: Post-upgrade --version timed out after 10s"
    }
    $verOut = $vp.StandardOutput.ReadToEnd().Trim()
    Assert ($vp.ExitCode -eq 0 -and $verOut -match ("^scratchpad " + [regex]::Escape($ExpectedVersion) + "\+")) "Post-upgrade --version '$verOut' matches '$ExpectedVersion'"

    $actualRunCmd = (Get-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "Scratchpad" -ErrorAction SilentlyContinue).Scratchpad
    Assert ($actualRunCmd -eq $expectedRunCmd) "Post-upgrade HKCU Run entry is exact quoted command: $actualRunCmd"

    $snapPostUpgrade = Get-OsSnapshot $InstallDir $DataDir

    # 7. Silent uninstall (NSIS _?= waits cleanly for uninstaller exit in-place)
    $rc3 = Invoke-InstallerWithTimeout $uninstPath @("/S", "_?=$InstallDir") 60 "Silent uninstall"
    Assert ($rc3 -eq 0) "Silent uninstall exited 0 (got $rc3)"

    # Wait briefly for uninstall completion and remove the in-place stub if _?= prevented self-delete.
    Start-Sleep -Milliseconds 300
    if (Test-Path -LiteralPath $uninstPath) {
        Remove-Item -LiteralPath $uninstPath -Force -ErrorAction SilentlyContinue
    }
    if ((Test-Path -LiteralPath $InstallDir) -and -not (Get-ChildItem -LiteralPath $InstallDir -Force)) {
        Remove-Item -LiteralPath $InstallDir -Force -ErrorAction SilentlyContinue
    }

    # 8. Assert zero leftover installed artifacts & registry entry, while user data survives
    Assert (-not [MutexProbe]::Exists($mutexName)) "SingleInstanceGuard mutex released after uninstall"
    Assert (-not (Test-Path -LiteralPath $exePath)) "Installed exe removed"
    Assert (-not (Test-Path -LiteralPath $startMenuLnk)) "Start Menu shortcut removed"
    Assert (-not (Test-Path -LiteralPath $desktopLnk)) "Desktop shortcut removed"
    $runAfterUninstall = (Get-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "Scratchpad" -ErrorAction SilentlyContinue).Scratchpad
    Assert ($null -eq $runAfterUninstall) "HKCU\...\Run\Scratchpad removed on uninstall"
    Assert (-not (Test-Path -LiteralPath $uninstallRegPath)) "Uninstall registry key removed"
    Assert (Test-Path -LiteralPath $seedPath) "User notes survived uninstall at $seedPath"
    Assert ([System.IO.File]::ReadAllText($seedPath, [System.Text.UTF8Encoding]::new($false)) -eq $seedContent) "User notes intact byte-for-byte after uninstall"

    $snapAfterUninstall = Get-OsSnapshot $InstallDir $DataDir

    if ($EmitStateDiff) {
        Write-Host "`n--- OS STATE DIFF (install -> upgrade -> uninstall) ---" -ForegroundColor Cyan
        Write-Host "Before:         appFiles=$($snapBefore.AppFiles.Count) run='$($snapBefore.RunValue)' startMenu=$($snapBefore.StartMenu) desktop=$($snapBefore.Desktop)"
        Write-Host "Pre-Upgrade:    appFiles=$($snapPreUpgrade.AppFiles -join ',') run='$($snapPreUpgrade.RunValue)' startMenu=$($snapPreUpgrade.StartMenu) desktop=$($snapPreUpgrade.Desktop)"
        Write-Host "Post-Upgrade:   appFiles=$($snapPostUpgrade.AppFiles -join ',') run='$($snapPostUpgrade.RunValue)' startMenu=$($snapPostUpgrade.StartMenu) desktop=$($snapPostUpgrade.Desktop)"
        Write-Host "After-Uninstall:appFiles=$($snapAfterUninstall.AppFiles.Count) run='$($snapAfterUninstall.RunValue)' startMenu=$($snapAfterUninstall.StartMenu) desktop=$($snapAfterUninstall.Desktop) userNotesKept=$($snapAfterUninstall.UserFiles -contains 'lifecycle-sentinel.md')"
    }

    Write-Host "`nInstaller lifecycle verification PASSED." -ForegroundColor Green
}
finally {
    Get-Process -Name "scratchpad" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    # Clean up sentinel and restore prior Run value / data dir if this ran on a developer machine.
    $sentinel = Join-Path $DataDir "lifecycle-sentinel.md"
    if (Test-Path -LiteralPath $sentinel) {
        Remove-Item -LiteralPath $sentinel -Force -ErrorAction SilentlyContinue
    }
    if ($null -ne $staleInstaller -and (Test-Path -LiteralPath $staleInstaller)) {
        Remove-Item -LiteralPath $staleInstaller -Force -ErrorAction SilentlyContinue
    }
    if ($null -ne $walSeedBytes -and (Test-Path -LiteralPath $walSeedPath)) {
        Remove-Item -LiteralPath $walSeedPath -Force -ErrorAction SilentlyContinue
    }
    if ($null -ne $preRunValue) {
        Set-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "Scratchpad" -Value $preRunValue -ErrorAction SilentlyContinue
    } else {
        Remove-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "Scratchpad" -ErrorAction SilentlyContinue
    }
    if ($backupDir -and (Test-Path -LiteralPath $backupDir)) {
        if (-not (Test-Path -LiteralPath $DataDir)) {
            Copy-Item -Path $backupDir -Destination $DataDir -Recurse -Force -ErrorAction SilentlyContinue
        }
        Remove-Item -LiteralPath $backupDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
