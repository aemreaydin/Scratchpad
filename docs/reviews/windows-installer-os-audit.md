# Windows Installer & OS-State Engineering Audit

- **Worktree**: `C:\Users\aeayd\Projects\Scratchpad\.worktrees\release-pipeline`
- **Binary inspected**: `target\release\scratchpad.exe` (13,081,088 bytes, `x64`, PE32+, built `2026-12-19 11:22:22`)
- **Commit**: `fc4e2836443a1ef59fc3dcfbe658bb1465b484b3` (`dirty=true`)
- **Scope**: Inno Setup installer, lifecycle verification harness, Win32 single-instance / shutdown / startup / DLL-hardening paths, storage reparse-point checks, and actual PE metadata/imports.

---

## 1. Actual PE & CLI Inspection Evidence

### `FileVersionInfo::GetVersionInfo` (`target\release\scratchpad.exe`)

```text
FileVersion        : 0.1.0+fc4e283.dirty
FileMajorPart      : 0
FileMinorPart      : 1
FileBuildPart      : 0
FilePrivatePart    : 0
ProductVersion     : 0.1.0+fc4e283.dirty
ProductMajorPart   : 0
ProductMinorPart   : 1
ProductBuildPart   : 0
ProductPrivatePart : 0
FileDescription    : Scratchpad - Instant Markdown Scratchpad
ProductName        : Scratchpad
CompanyName        : Scratchpad
InternalName       : scratchpad
OriginalFilename   : scratchpad.exe
LegalCopyright     : MIT OR Apache-2.0
Comments           : commit=fc4e2836443a1ef59fc3dcfbe658bb1465b484b3 target=x86_64-pc-windows-msvc profile=release dirty=true
```

### `scratchpad.exe --version` (redirected stdout, `CreateNoWindow = true`)

```text
EXIT=0
STDOUT=[scratchpad 0.1.0+fc4e283.dirty (commit fc4e2836443a1ef59fc3dcfbe658bb1465b484b3, x86_64-pc-windows-msvc, release, dirty=true)
]
STDERR=[]
```

### `dumpbin /headers /dependents /loadconfig` (VS 18 Community, Dump Version `14.51.36257.0`)

Key PE header values:
- **Machine / Magic**: `8664` (`x64`), `20B` (`PE32+`), linker `14.51`
- **Subsystem**: `2` (`Windows GUI`) — no console allocation flash
- **OS / Subsystem version**: `6.00` / `6.00`
- **Checksum**: `0` (unsigned binary)
- **Certificates Directory**: `[0]` RVA / `[0]` size (no Authenticode signature)
- **DLL Characteristics**: `8160` (`High Entropy Virtual Addresses`, `Dynamic base`, `NX compatible`, `Terminal Server Aware`)
- **Debug Directories**:
  - `cv`: `Format: RSDS, {273906FE-CC21-4EEC-9BCF-00D3EEC02A72}, 1, scratchpad.pdb` (basename only — no absolute local path leaked)
  - `feat`: `Pre-VC++ 11.00=231, C/C++=32, /GS=32, /sdl=0, guardN=32`
- **Load Configuration Directory**:
  - **`0000 Dependent Load Flag`** (`DependentLoadFlags = 0` — OS loader is **not** restricted to `System32` for static imports)
  - `00000100 Guard Flags` (`CF instrumented`), `Guard CF function count: 0` (CRT stub only; Rust code not compiled with CFG)
- **Delay Import Directory**: `[0]` RVA / `[0]` size (none)

Static import dependencies (34 DLLs):
```text
kernel32.dll                        advapi32.dll
api-ms-win-core-synch-l1-2-0.dll    oleaut32.dll
uiautomationcore.dll                user32.dll
dwmapi.dll                          ole32.dll
shell32.dll                         combase.dll
comctl32.dll                        dwrite.dll
gdi32.dll                           winmm.dll
imm32.dll                           api-ms-win-shcore-scaling-l1-1-1.dll
ntdll.dll                           icuuc.dll
dxgi.dll                            d3d11.dll
dcomp.dll                           psapi.dll
userenv.dll                         api-ms-win-core-winrt-l1-1-0.dll
api-ms-win-core-winrt-error-l1-1-0.dll
bcryptprimitives.dll                KERNEL32.dll
VCRUNTIME140.dll                    api-ms-win-crt-string-l1-1-0.dll
api-ms-win-crt-math-l1-1-0.dll      api-ms-win-crt-runtime-l1-1-0.dll
api-ms-win-crt-stdio-l1-1-0.dll     api-ms-win-crt-locale-l1-1-0.dll
api-ms-win-crt-heap-l1-1-0.dll
```

---

## 2. Severity-Ranked Findings

| # | Severity | Area | Location | Summary |
|---|---|---|---|---|
| F1 | **High** | Shutdown / Upgrade | `packaging/windows/scratchpad.iss:115-116,151-153` vs `crates/scratchpad-platform/src/windows_adapter.rs:782-786` | `FindWindowExW(..., '')` passes non-NULL `L""` instead of `NULL`, so primary `WM_APP_QUIT` **never matches** `"Scratchpad Message Host"` and always stalls 5,000 ms before `--quit` fallback. |
| F2 | **High** | DLL Hijacking / Deployment | `target\release\scratchpad.exe` (`dumpbin /loadconfig`, `/dependents`), `crates/scratchpad-platform/src/windows_adapter.rs:110` | `DependentLoadFlags = 0` leaves all 34 static imports (incl. `dwrite.dll`, `dxgi.dll`, `dcomp.dll`, `dwmapi.dll`, `winmm.dll`, `icuuc.dll`, `VCRUNTIME140.dll`) exposed to user-writable `{localappdata}\Programs\Scratchpad` planting before `main()` runs; `VCRUNTIME140.dll` is also dynamically imported (fails on clean Windows without VC++ Redistributable). |
| F3 | **High** | Uninstall Data Safety | `packaging/windows/scratchpad.iss:98-100` | `[UninstallDelete]` uses `Type: filesandordirs; Name: "{app}"` while comment claims "empty install directory artifacts only"; recursively wipes any unrelated/user files inside `{app}` (catastrophic if user overrides install dir to a shared folder). |
| F4 | **High** | Reparse-Point / Purge Safety | `packaging/windows/scratchpad.iss:260-265` | `/PURGEDATA=1` runs `DelTree(dataDir, True, True, True)` with no reparse-point check; if `%LOCALAPPDATA%\Scratchpad` is a junction/symlink to another folder, uninstall can recursively wipe the target directory. |
| F5 | **High** | Run Entry / Upgrade | `packaging/windows/scratchpad.iss:90,217-222` | Disabling launch-at-login in Settings UI deletes `HKCU\...\Run\Scratchpad`, but Inno's default `UsePreviousTasks=yes` silently **re-enables** it on upgrade if `startup` was originally ticked during install. |
| F6 | **Medium** | Shutdown / Upgrade Race | `packaging/windows/scratchpad.iss:149-180` | `StopRunningScratchpad` neither retries `FindWindowExW`/`PostMessageW` in its polling loop, nor waits for process termination after the mutex handle closes (mutex drop precedes image unmap), and `--quit` fallback at line 165 runs `{app}\scratchpad.exe` which may not exist if install dir changed. |
| F7 | **Medium** | Early Startup / Quit Drop | `crates/scratchpad-platform/src/windows_adapter.rs:161-195,616,834-836,926-933` | (a) `GWLP_USERDATA` is set *after* `register_or_refresh_tray` (`Shell_NotifyIconW`), dropping `WM_APP_QUIT` arriving in that window; (b) `request_named_instance_quit` never retries `FindWindowExW`/`PostMessageW` inside its polling loop; (c) `tx` is `bounded(16)` and `WM_APP_QUIT` uses `try_send` and discards failure. |
| F8 | **Medium** | Elevation / UIPI Relaunch | `packaging/windows/scratchpad.iss:95-96,203-206` | `[Run]` entries omit `runasoriginaluser`; if an upgrade/install is launched elevated, Scratchpad relaunches at High IL, breaking non-elevated Explorer hotkey/second-instance summon and future non-elevated `--quit` upgrades via UIPI. |
| F9 | **Medium** | Reparse-Point TOCTOU | `crates/scratchpad-storage/src/workspace_store.rs:393-400`, `crates/scratchpad-storage/src/win_fs.rs:220-244,252-355` | `ensure_dir` calls `SetFileAttributesW(FILE_ATTRIBUTE_NOT_CONTENT_INDEXED)` **before** `is_reparse_point` runs; leaf-only `GetFileAttributesW` leaves ancestor dirs, `instance.lock`, and `*.md.bak.*` unchecked; `CreateFileW` omits `FILE_FLAG_OPEN_REPARSE_POINT`. |
| F10 | **Medium** | Test Harness Gaps | `scripts/verify-installer-lifecycle.ps1:107,124-126,140-145,173-190` | Harness never passes `/TASKS="desktopicon,startup"`, never asserts relaunch mutex re-acquisition after upgrade, never checks `Uninstall\{AppId}_is1` registry keys, and never tests `/PURGEDATA=1`. |
| F11 | **Low** | Silent Startup Failures | `crates/scratchpad-app/src/main.rs:426-429,471-478` | Fatal startup errors (incl. `ReparsePointRejected` on `%LOCALAPPDATA%\Scratchpad`) only `eprintln!` and `return` with exit code `0` under `windows_subsystem = "windows"`, giving zero user feedback. |
| F12 | **Low** | Minor OS-State / Build Drift | `packaging/windows/scratchpad.iss:92,251`, `crates/scratchpad-app/build.rs:68-77`, `.github/workflows/release.yml:55` | Uninstall leaves `HKCU\...\Explorer\StartupApproved\Run\Scratchpad` if user disabled startup via Task Manager; `build.rs` appends `.dirty` on dirty trees whereas `release.yml` omits it (`display_version` diverges on local dirty builds). |
| F13 | **Low** | Pre-existing / Benign Notes | `target\release\scratchpad.exe` (`/dependents`), `crates/scratchpad-platform/src/windows_adapter.rs:142-196` | Duplicate `kernel32.dll` / `KERNEL32.dll` import table entries (harmless on NTFS); `request_named_instance_quit` passes full `timeout` instead of remaining deadline to `WaitForSingleObject`; `Local\` mutex does not verify `FindWindowExW` HWND owner image path (portable copy running from another folder will be closed and replaced by `{app}`). |

---

## 3. Detailed Findings & Recommended Fixes

### F1 — `FindWindowExW(..., '')` never matches `"Scratchpad Message Host"` (High)
- **Evidence**:
  - `packaging/windows/scratchpad.iss:115-116`: declares `lpszWindow: string`.
  - `packaging/windows/scratchpad.iss:151`: calls `FindWindowExW(0, 0, '{#HotkeyWindowClass}', '')`.
  - In Inno Setup Pascal Script, an empty `string` marshals as a non-NULL pointer to `L"\0"`, **not** `NULL`. Win32 `FindWindowExW` matches only windows whose title is literally `""`.
  - `crates/scratchpad-platform/src/windows_adapter.rs:782-786`: creates the window with title `w!("Scratchpad Message Host")`.
- **Impact**: Primary graceful `WM_APP_QUIT` shutdown in `StopRunningScratchpad` **always returns `hwnd = 0`**, burns the full `5000 ms` polling timeout on every upgrade and uninstall while running, and relies solely on the `--quit` fallback.
- **Fix**: Replace `FindWindowExW` with Inno Setup's built-in `FindWindowByClassName('{#HotkeyWindowClass}')` (or declare `lpszWindow: LongInt` and pass `0`).

### F2 — `DependentLoadFlags = 0` & dynamic `VCRUNTIME140.dll` import (High)
- **Evidence**:
  - `dumpbin /loadconfig`: `0000 Dependent Load Flag`.
  - `crates/scratchpad-platform/src/windows_adapter.rs:110`: calls `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS)` — only runs *after* OS loader finishes resolving static imports. Also `LOAD_LIBRARY_SEARCH_DEFAULT_DIRS` (`0x1000`) includes `LOAD_LIBRARY_SEARCH_APPLICATION_DIR` (`0x0200`) and `LOAD_LIBRARY_SEARCH_USER_DIRS` (`0x0400`), which are unnecessary because Scratchpad ships **zero** sidecar DLLs in `{app}`.
  - `dumpbin /dependents`: 34 static imports including `dwmapi.dll`, `dwrite.dll`, `dxgi.dll`, `d3d11.dll`, `dcomp.dll`, `winmm.dll`, `icuuc.dll`, `comctl32.dll`, `uiautomationcore.dll`, `psapi.dll`, `userenv.dll`, and `VCRUNTIME140.dll`.
  - Per-user install dir `{localappdata}\Programs\Scratchpad` is writable by the user token without elevation.
- **Impact**:
  1. Any DLL planted in `{app}` matching an imported name (e.g. `dwmapi.dll`, `dwrite.dll`, `VCRUNTIME140.dll`) executes before `main()` runs.
  2. Clean Windows 10/11 machines lacking VC++ 2015–2022 Redistributable x64 will fail to launch with missing `VCRUNTIME140.dll`.
- **Fix**:
  1. Add linker flag `/DEPENDENTLOADFLAG:0x800` (`LOAD_LIBRARY_SEARCH_SYSTEM32`) in `crates/scratchpad-app/build.rs` (via `cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800`).
  2. Tighten `SetDefaultDllDirectories` in `windows_adapter.rs:110` to `LOAD_LIBRARY_SEARCH_SYSTEM32` (after verifying no GPUI/COM dependency loads from `%APPDIR%`).
  3. Either statically link the CRT (`+crt-static` for MSVC target in `.cargo/config.toml` after confirming `gpui` compatibility) or bundle/check the VC++ Redistributable in the installer.

### F3 — `[UninstallDelete]` deletes entire `{app}` recursively (High)
- **Evidence**: `packaging/windows/scratchpad.iss:98-100`:
  ```iss
  ; Remove empty install directory artifacts only; user data in %LOCALAPPDATA%\Scratchpad is preserved.
  Type: filesandordirs; Name: "{app}"
  ```
- **Impact**: Contradicts its own comment. Inno already removes installed files tracked in `unins000.dat`; `filesandordirs` wipes any extra files or subdirectories in `{app}` (e.g. user notes passed via `--data-dir`, or unrelated files if installed into a shared folder like `D:\Tools`).
- **Fix**: Change to `Type: dirifempty; Name: "{app}"`.

### F4 — `/PURGEDATA=1` deletes through junctions/symlinks (High)
- **Evidence**: `packaging/windows/scratchpad.iss:260-265` calls `DelTree(dataDir, True, True, True)` on `ExpandConstant('{localappdata}\Scratchpad')` without checking `FILE_ATTRIBUTE_REPARSE_POINT`.
- **Impact**: If `%LOCALAPPDATA%\Scratchpad` is a junction or directory symlink, `/PURGEDATA=1` can delete contents of the link target instead of stopping or removing only the link.
- **Fix**: P/Invoke `GetFileAttributesW(dataDir)` in `[Code]`; if `(attrs and $0400) <> 0` (`FILE_ATTRIBUTE_REPARSE_POINT`), refuse recursive deletion and log a warning (or remove only the link via `RemoveDirectoryW` if explicitly desired).

### F5 — `UsePreviousTasks=yes` re-enables startup after Settings UI disabled it (High)
- **Evidence**:
  - `packaging/windows/scratchpad.iss:56,79,90`: `UsePreviousTasks` defaults to `yes` in Inno Setup 6.
  - Scenario: User installs with `startup` checked → later toggles "Launch at login" **off** in Settings UI (`WindowsStartupRegistrar::set_enabled(false, ...)` deletes `HKCU\...\Run\Scratchpad`) → upgrades Scratchpad → Inno replays remembered task `startup` and re-executes `[Registry]` line 90, silently **re-creating** `HKCU\...\Run\Scratchpad`.
- **Impact**: Violates user preference on upgrade. Note that `SettingsView::new` (`settings_view.rs:184-189`) reads the live registry on open, so the UI will show it flipped back on — proving the state actually regressed.
- **Fix**: Add `Flags: uninsdeletevalue; Check: ShouldWriteStartupTask` on line 90, where during upgrades (`HadUninstallEntryBeforeInstall`), `ShouldWriteStartupTask` only returns `True` if `HadStartupEntryBeforeInstall` was also `True` (or explicitly set via `/TASKS=startup` on the command line), or set `UsePreviousTasks=no` and rely on `CurStepChanged` (`ssPostInstall`) to preserve/reconcile an existing `Run` entry.

### F6 — `StopRunningScratchpad` polling & process-exit race (Medium)
- **Evidence**: `packaging/windows/scratchpad.iss:149-180`.
  1. `FindWindowExW` / `PostMessageW` is called once before the loop (lines 151–153), never retried if the app was still starting up.
  2. Loop terminates as soon as `IsScratchpadMutexPresent()` returns `False` (lines 156, 173, 179). Because `SingleInstanceGuard::drop` closes the mutex handle while `main()` is unwinding, the PE image can still be mapped during CRT/DLL teardown when Inno proceeds to replace `scratchpad.exe`.
  3. Line 165 invokes `ExpandConstant('{app}\{#AppExeName}') --quit`, which does not exist yet if an upgrade changes install dir (leaving `UsePreviousAppDir` overridden).
  4. Note on `CloseApplications=yes` (`scratchpad.iss:67-69`): Inno runs `PrepareToInstall` **before** Restart Manager executes `CloseApplications`. If `PrepareToInstall` returns an error string (line 195), Setup aborts *before* Restart Manager ever runs — so `CloseApplications=yes` only helps if the process is still running/mapped *after* `PrepareToInstall` returns `''`.
- **Fix**:
  - Inside the polling loop, if `hwnd = 0`, re-query `FindWindowByClassName` and post `WM_APP_QUIT`.
  - Capture `pid` via `GetWindowThreadProcessId` before posting `WM_APP_QUIT`, open `OpenProcess(SYNCHRONIZE, False, pid)`, and `WaitForSingleObject` for actual process exit (instead of polling the mutex alone).
  - Read `PrevInstallLocation` from `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{9B4E7F12-6C38-4A51-8E94-2D7B1F0A53C1}_is1` for the `--quit` fallback if `{app}\scratchpad.exe` is missing.

### F7 — Early-startup `WM_APP_QUIT` drop & bounded channel drop (Medium)
- **Evidence**:
  - `crates/scratchpad-platform/src/windows_adapter.rs:834-835`: `state.register_or_refresh_tray(hwnd, true, None)` (calls `Shell_NotifyIconW`, which can block on Explorer) executes **before** `SetWindowLongPtrW(hwnd, GWLP_USERDATA, ...)`. In `hotkey_wnd_proc:927`, `if !ptr.is_null()` silently drops `WM_APP_QUIT` arriving during that gap.
  - `crates/scratchpad-platform/src/windows_adapter.rs:161-195`: `request_named_instance_quit` calls `FindWindowExW`/`PostMessageW` once; if the window does not exist yet, it spins for `timeout` checking `OpenMutexW` without ever retrying.
  - `crates/scratchpad-platform/src/windows_adapter.rs:616,929`: `tx` is `async_channel::bounded(16)` and `WM_APP_QUIT` calls `let _ = (*ptr).tx.try_send(HotkeyEvent::QuitApp);` — if 16 events are queued (e.g., while GPUI is stalled or opening Settings in `main.rs:798-808`), quit is silently dropped and `hotkey_wnd_proc` returns `LRESULT(0)`.
- **Fix**:
  - Set `GWLP_USERDATA` immediately after `CreateWindowExW` (before `RegisterHotKey` and `register_or_refresh_tray`), updating `msg_hwnd_slot` after.
  - Retry `FindWindowExW` + `PostMessageW` inside the polling loop of `request_named_instance_quit` (with a `sent_to_hwnd` tracker).
  - Add a dedicated `AtomicBool` quit flag or separate bounded(1)/unbounded quit signal (or retry `try_send`) so `QuitApp` can never be dropped by queued hotkey/tray events.

### F8 — Missing `runasoriginaluser` on `[Run]` entries (Medium)
- **Evidence**: `packaging/windows/scratchpad.iss:95-96`.
- **Impact**: Even with `PrivilegesRequired=lowest`, if a user runs Setup via "Run as administrator" or from an elevated shell, `[Run]` relaunches `scratchpad.exe --start-hidden` at High IL. Non-elevated Explorer/user processes then hit UIPI blocks for `PostMessageW(WM_APP_SUMMON)` and future non-elevated upgrades' `WM_APP_QUIT`.
- **Fix**: Add `runasoriginaluser` to `Flags:` on lines 95–96 (`postinstall nowait skipifsilent runasoriginaluser` and `nowait runasoriginaluser`).

### F9 — Reparse-point check ordering & TOCTOU in storage (Medium)
- **Evidence**:
  - `crates/scratchpad-storage/src/workspace_store.rs:393-400` and `crates/scratchpad-storage/src/store.rs:98-105`: `fs.ensure_dir(&dir)` runs **before** `fs.is_reparse_point(&dir)`. `ensure_dir` (`win_fs.rs:226-227`) creates/opens the dir and calls `SetFileAttributesW(FILE_ATTRIBUTE_NOT_CONTENT_INDEXED)`, mutating the target before rejection.
  - `crates/scratchpad-storage/src/win_fs.rs:231-244`: `GetFileAttributesW` inspects only the leaf path; ancestor symlinks, `instance.lock`, and `*.md.bak.*` are not checked.
  - `crates/scratchpad-storage/src/win_fs.rs:256,298,341,366`: `CreateFileW` does not pass `FILE_FLAG_OPEN_REPARSE_POINT` (0x00200000), leaving a TOCTOU window between `is_reparse_point` and handle open.
- **Fix**: Check `is_reparse_point` *before* `mark_not_content_indexed` (and only call `create_dir_all` if absent). For sensitive opens (`instance.lock`, primary `.md`, `.wal`, tmp files), pass `FILE_FLAG_OPEN_REPARSE_POINT` and validate handle attributes via `GetFileInformationByHandle`.

### F10 — `verify-installer-lifecycle.ps1` coverage gaps (Medium)
- **Evidence**:
  - Line 107 passes `/TASKS="desktopicon"` only; `[Registry]` line 90 (`Tasks: startup`) is never exercised end-to-end.
  - Lines 143–145 sleep 500 ms after upgrade and never assert that `ShouldRelaunchAfterUpgrade` actually relaunched the binary and re-acquired `Local\Scratchpad.InstantWidget.SingleInstance.v1` (so line 183 passes trivially even if relaunch failed).
  - Never asserts `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{9B4E7F12-6C38-4A51-8E94-2D7B1F0A53C1}_is1` contents before/after uninstall.
  - Never tests `/PURGEDATA=1` or the Settings-disabled-then-upgrade case (F5).
- **Fix**: Add a second pass or assertions covering `/TASKS="desktopicon,startup"`, post-upgrade mutex re-acquisition (with new exe PID), ARP uninstall key verification/cleanup, Settings-disabled upgrade persistence, and `/PURGEDATA=1` (including rejecting a junction).

### F11 — Silent exit-0 on fatal startup errors (Low)
- **Evidence**: `crates/scratchpad-app/src/main.rs:426-429,471-478`.
- **Impact**: With `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`, `eprintln!` goes nowhere and `return` exits `0`. If `%LOCALAPPDATA%\Scratchpad` triggers `ReparsePointRejected` (including legitimate OneDrive/junction redirects), the app silently disappears with no message box.
- **Fix**: Show a minimal Win32 `MessageBoxW` (or write via `write_cli_stdout` when attached) and call `std::process::exit(1)` on fatal init errors.

### F12 — Minor OS-state & dirty-version drift (Low)
- **Evidence**:
  - `packaging/windows/scratchpad.iss:92,251`: Removes `HKCU\...\Run\Scratchpad` but leaves `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run\Scratchpad` if the user ever disabled Scratchpad via Task Manager.
  - `crates/scratchpad-app/build.rs:68-77` appends `.dirty` on dirty working trees (confirmed on inspected binary: `0.1.0+fc4e283.dirty`), whereas `.github/workflows/release.yml:55` computes `display_version` strictly as `$ver+$shortSha`. CI runs clean so release builds match, but local release installer builds from a dirty tree will embed `.dirty` in `scratchpad.exe` without matching `AppDisplayVersion`.
- **Fix**: Optionally delete `StartupApproved\Run\Scratchpad` on uninstall (best-effort, `dontcreatekey`), and fail/warn in local packaging scripts if `dirty=true`.

### F13 — Benign / Low-priority notes (Low)
- `dumpbin /dependents` lists both `kernel32.dll` and `KERNEL32.dll` (case-different import libs, harmless on NTFS).
- `request_named_instance_quit` (`windows_adapter.rs:177`) passes the full `timeout` instead of `deadline.saturating_duration_since(Instant::now())` to `WaitForSingleObject`.
- `SingleInstanceGuard` uses `Local\Scratchpad.InstantWidget.SingleInstance.v1` (good: session-scoped for multi-user/RDP). Upgrading `{app}` while a **portable** copy runs from another directory will close the portable copy via the shared mutex/window class and relaunch `{app}\scratchpad.exe`.
- `build.rs:173-178` & `scratchpad.iss:43-46`: keeping numeric `FILEVERSION`/`PRODUCTVERSION` build part `0` prevents `0.1.0-rc.1` from outranking `0.1.0`, and `Flags: ignoreversion` on `[Files]` line 82 ensures prerelease → stable upgrades (and rollbacks) always overwrite `scratchpad.exe`.
- `write_cli_stdout` (`windows_adapter.rs:117-138`): verified working cleanly for redirected stdout (`EXIT=0`, exact UTF-8 banner).

---

## 4. Before / After OS-State Diff Matrix

| OS Artifact | Before Install | After Fresh Install (`/TASKS="desktopicon,startup"`) | After In-Place Silent Upgrade (running) | After Silent Uninstall (default) | After Silent Uninstall (`/PURGEDATA=1`) |
|---|---|---|---|---|---|
| `{localappdata}\Programs\Scratchpad\scratchpad.exe` | Absent | Present (GUI subsystem `2`, `ignoreversion`) | Replaced atomically in-place; relaunched `--start-hidden` *(note F8 if elevated)* | Removed | Removed |
| `{localappdata}\Programs\Scratchpad\unins000.exe` / `.dat` | Absent | Present | Updated | Removed | Removed |
| `{localappdata}\Programs\Scratchpad\*` (extra user files) | Absent | Absent | Preserved | **Deleted (F3 bug!)** — should stay if `dirifempty` | **Deleted (F3 bug!)** |
| `{localappdata}\Programs\Scratchpad\` (dir) | Absent | Present | Present | Removed | Removed |
| `{localappdata}\Scratchpad\` (`manifest.*`, `meta.*`, `tab-*`, `instance.lock`) | Absent (or pre-existing) | Created on first launch | Preserved byte-for-byte | **Preserved** | **Recursively deleted — no reparse guard (F4 bug!)** |
| `{autoprograms}\Scratchpad.lnk` | Absent | Present → `{app}\scratchpad.exe` | Present (refreshed) | Removed | Removed |
| `{autodesktop}\Scratchpad.lnk` | Absent | Present (if `desktopicon` task) | Preserved (if `UsePreviousTasks=yes`) | Removed | Removed |
| `HKCU\...\CurrentVersion\Run\Scratchpad` | Absent | `"{localappdata}\Programs\Scratchpad\scratchpad.exe" --start-hidden` (`REG_SZ`) | Rewritten to quoted `"{app}\scratchpad.exe" --start-hidden` *(F5 bug if disabled in Settings after task install)* | Removed (lines 92 & 251) | Removed |
| `HKCU\...\Explorer\StartupApproved\Run\Scratchpad` | Absent | Absent (created by Task Manager if user toggles there) | Unchanged | **Leftover if created by Task Manager (F12)** | **Leftover if created by Task Manager (F12)** |
| `HKCU\...\Uninstall\{9B4E7F12-6C38-4A51-8E94-2D7B1F0A53C1}_is1` | Absent | Present (`DisplayName=Scratchpad`, `DisplayVersion={AppVersion}`, `DisplayIcon={app}\scratchpad.exe`) | Updated in-place (single entry shared via fixed `AppId`) | Removed | Removed |
| Mutex `Local\Scratchpad.InstantWidget.SingleInstance.v1` | Absent | Absent until launched | Closed *(via `--quit` fallback due to F1)* → re-acquired on relaunch | Closed & absent | Closed & absent |
| Hidden window `Scratchpad.HotkeyMessageWindow.v1` | Absent | Absent until launched | Destroyed on quit → recreated on relaunch | Absent | Absent |
| System env / `PATH` / `HKLM` | Unchanged | Unchanged (`ChangesEnvironment=no`, `PrivilegesRequired=lowest`) | Unchanged | Unchanged | Unchanged |

---

## 5. Priority Remediation Order

1. **Fix F1 (`scratchpad.iss:151`)**: Switch to `FindWindowByClassName('{#HotkeyWindowClass}')` (instant win; eliminates guaranteed 5 s hang on every running upgrade/uninstall).
2. **Fix F3 & F4 (`scratchpad.iss:100,263-264`)**: `Type: dirifempty` and reparse-point guard before `DelTree` on `/PURGEDATA=1`.
3. **Fix F2 (`build.rs`, `windows_adapter.rs:110`)**: Add `/DEPENDENTLOADFLAG:0x800` and tighten `SetDefaultDllDirectories` to `LOAD_LIBRARY_SEARCH_SYSTEM32`; decide on static CRT vs VC++ redistributable.
4. **Fix F5, F6, F7, F8**: Honor Settings-UI startup opt-out on upgrade, wait on process handle in `StopRunningScratchpad`, move `GWLP_USERDATA` before `register_or_refresh_tray`, retry `FindWindowExW` in quit loops, ensure `QuitApp` cannot be dropped by `bounded(16)`, and add `runasoriginaluser` to `[Run]`.
5. **Fix F9, F10, F11**: Order `is_reparse_point` before `mark_not_content_indexed` + add `FILE_FLAG_OPEN_REPARSE_POINT`, close lifecycle test harness gaps, and surface fatal startup errors with a `MessageBoxW` + exit code `1`.
