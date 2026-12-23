use std::path::PathBuf;

/// Resolves the platform-native application data directory for Scratchpad:
/// - Windows: `%LOCALAPPDATA%\Scratchpad` via `SHGetKnownFolderPath(FOLDERID_LocalAppData)`
/// - macOS: `~/Library/Application Support/Scratchpad`
/// - Linux/other Unix: `$XDG_DATA_HOME/scratchpad` or `~/.local/share/scratchpad`
pub fn default_storage_dir() -> PathBuf {
    #[cfg(windows)]
    {
        use windows::Win32::System::Com::CoTaskMemFree;
        use windows::Win32::UI::Shell::{
            FOLDERID_LocalAppData, KF_FLAG_CREATE, SHGetKnownFolderPath,
        };
        unsafe {
            if let Ok(pwstr) = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_CREATE, None) {
                let s = pwstr.to_string().unwrap_or_default();
                CoTaskMemFree(Some(pwstr.0.cast()));
                if !s.is_empty() {
                    return PathBuf::from(s).join("Scratchpad");
                }
            }
        }
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("Scratchpad")
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("Scratchpad");
        }
        // Fallback via POSIX passwd entry if HOME is unset (e.g. LaunchAgent edge case).
        unsafe {
            let pw = libc::getpwuid(libc::getuid());
            if !pw.is_null() && !(*pw).pw_dir.is_null() {
                let cstr = std::ffi::CStr::from_ptr((*pw).pw_dir);
                if let Ok(home_str) = cstr.to_str()
                    && !home_str.is_empty()
                {
                    return PathBuf::from(home_str)
                        .join("Library")
                        .join("Application Support")
                        .join("Scratchpad");
                }
            }
        }
        std::env::temp_dir().join("Scratchpad")
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(xdg).join("scratchpad");
        }
        if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("scratchpad");
        }
        std::env::temp_dir().join("scratchpad")
    }
}
