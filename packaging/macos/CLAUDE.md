# macOS Packaging (`packaging/macos/`)

```bash
./scripts/bundle-macos.sh release
codesign --verify --deep --strict dist/Scratchpad.app
```

- **Bundle identity:** Keep `CFBundleExecutable = Scratchpad`, `CFBundleName = Scratchpad`, `CFBundleDisplayName = Scratchpad`, `CFBundleIdentifier = com.scratchpad.app`, and `LSUIElement = true` in `Info.plist`. `scripts/bundle-macos.sh` installs the binary at `Contents/MacOS/Scratchpad` so macOS Login Items and Activity Monitor show `Scratchpad` (capitalized).
- **Stable code signing:** `scripts/bundle-macos.sh` auto-selects `Developer ID Application` or `Apple Development` (override via `MACOS_SIGN_IDENTITY`) and falls back to ad-hoc `"-"` only when no cert exists. Real certs anchor TCC Accessibility across rebuilds and provide a Team ID for `backgroundtaskmanagementd`; ad-hoc signatures pin TCC to a per-build `cdhash`.
