# macOS Platform (`crates/scratchpad-platform/src/macos/`)

- **Metal Toolchain:** `gpui_platform_apple` compiles Metal shaders; if `xcrun metal --version` fails, run `xcodebuild -downloadComponent MetalToolchain`.
- **Focusable popup window:** Use `WindowKind::Normal` (not `WindowKind::PopUp` `NonactivatingPanel` `NSPanel`) so clicking a pinned unfocused window activates the app and becomes key. Keep `capture_any_mouse_down` activation in `view.rs` and `is_window_key(hwnd)` in `main.rs` toggle checks.
- **Hidden-first chrome:** Open the popup hidden, run `configure_popup_chrome` + `position_popup`, then arm `observe_window_activation` with a blur-suppression grace window to prevent spurious launch auto-hide.
- **Accessory mode & corner radius:** Keep `WindowingRequest::Headless` at startup (`ActivationPolicy::Accessory`, no Dock icon) and query native `_cornerRadius` via `window_corner_radius(raw_handle)` (`16 pt` on macOS 26+).
- **Hotkeys & TCC:** Use Carbon `RegisterEventHotKey` (zero Input Monitoring permission) with `is_reserved_macos_hotkey`. On untrusted `AXIsProcessTrusted()`, prompt via `AXIsProcessTrustedWithOptions` and open `Privacy & Security → Accessibility`.
- **Login Items:** Use dynamic `dlopen` of `ServiceManagement.framework` (`SMAppService.mainAppService`) for `.app` bundles (removing legacy `~/Library/LaunchAgents/com.scratchpad.app.plist`); fall back to LaunchAgents plist only for unbundled dev binaries or macOS 12. Detect login launch via `keyAELaunchedAsLogInItem`.
- **Durability & clipboard:** Use `0o700`/`0o600` modes and `fcntl(fd, F_FULLFSYNC)` + parent-dir `fsync` in storage. Attach `org.nspasteboard.TransientType` / `ConcealedType` when `exclude_from_history` is true.
