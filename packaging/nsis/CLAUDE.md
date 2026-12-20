# Windows NSIS Packaging (`packaging/nsis/`)

```powershell
cargo packager --release --formats nsis
.\scripts\verify-release-versions.ps1 -InstallerPath dist\Scratchpad-<ver>-windows-x86_64-setup.exe
.\scripts\verify-installer-lifecycle.ps1 -InstallerPath dist\Scratchpad-<ver>-windows-x86_64-setup.exe
```

- **Per-user & downgrade safety:** Keep `RequestExecutionLevel user`, `$LOCALAPPDATA\Programs\Scratchpad`, and `allowDowngrades = false` (`SemverCompare`). Keep `Packager.toml` `version` pure SemVer (no `+sha`).
- **Upgrade/uninstall invariants:** Stop running instances via `WM_APP_QUIT` (5s) + `--quit` (2s), preserve `HKCU\...\Run\Scratchpad` opt-out across upgrades, delete `Run` on uninstall, and keep `%LOCALAPPDATA%\Scratchpad` unless `/PURGEDATA=1` is passed and `GetFileAttributesW` confirms no `FILE_ATTRIBUTE_REPARSE_POINT (0x400)`.
- **Signing:** `scripts/sign-windows.ps1` uses SHA-256 + RFC 3161 timestamp, cleans temp `.pfx` in `finally`, and fails closed when `-RequireSigning` (`vars.REQUIRE_SIGNING == 'true'`) is set.
