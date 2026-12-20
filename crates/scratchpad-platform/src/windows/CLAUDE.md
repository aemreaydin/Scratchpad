# Windows Platform (`crates/scratchpad-platform/src/windows/`)

- **DLL hijacking defense:** Keep `/DEPENDENTLOADFLAG:0x800` in `crates/scratchpad-app/build.rs` and call `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)` first inside `init_process_windows()`.
- **Tray & hotkey host window:** Use a hidden `WS_EX_TOOLWINDOW` (never `HWND_MESSAGE`) so `TaskbarCreated` and `WM_ENDSESSION` broadcasts arrive. Set `GWLP_USERDATA` before `Shell_NotifyIconW`, enforce `is_reserved_windows_hotkey`, and deliver `WM_APP_QUIT` via `force_send` so a full channel never drops shutdown.
- **Single-instance shutdown:** Guard with `Local\Scratchpad.InstantWidget.SingleInstance.v1` mutex; `request_named_instance_quit` must retry `FindWindowExW` (`Scratchpad.HotkeyMessageWindow.v1`, `NULL` title) + `PostMessageW(WM_APP_QUIT)` across its deadline.
- **Clipboard hygiene:** Volatile-zeroize temporary UTF-16 buffers (`write_volatile`) in `write_clipboard_text`, and write `0u32` to the Windows clipboard-history exclusion formats when `exclude_from_history` is true.
- **Storage (`win_fs.rs`):** Keep `\\?\` verbatim paths, `FlushFileBuffers`, open-handle NTFS `FileRenameInfoEx` (`POSIX_SEMANTICS | REPLACE_IF_EXISTS`) with `MoveFileExW` fallback, and `LockFileEx`.
- **Cross-OS lint blind spot:** Audit `#[cfg(windows)]` edits carefully for `clippy::needless_return` and unused imports when working from macOS; CI enforces `-D warnings` on Windows.
