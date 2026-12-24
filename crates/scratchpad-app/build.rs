use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[allow(dead_code)]
struct BuildVersionMeta {
    major: u16,
    minor: u16,
    patch: u16,
    base_version: String,
    display_version: String,
    git_sha: String,
    git_short_sha: String,
    git_dirty: bool,
    target: String,
    profile: String,
    comments: String,
}

fn slugify(stem: &str) -> String {
    let mut out = String::new();
    let mut prev_underscore = false;
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_underscore = false;
        } else if ch == '-' {
            out.push('-');
            prev_underscore = false;
        } else if !prev_underscore && !out.is_empty() {
            out.push('_');
            prev_underscore = true;
        }
    }
    let trimmed = out.trim_matches(|c| c == '_' || c == '-').to_owned();
    if trimmed.is_empty() {
        "theme".to_owned()
    } else if trimmed.len() > 64 {
        trimmed[..64].trim_end_matches(['_', '-']).to_owned()
    } else {
        trimmed
    }
}

fn format_label(stem: &str) -> String {
    stem.replace('_', " ").replace("Rose Pine", "Rosé Pine")
}

fn canonical_escape(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .replace('"', "\\\"")
}

fn bundle_themes() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let themes_dir = manifest_dir.join("themes");
    println!("cargo:rerun-if-changed={}", themes_dir.display());

    let mut entries: Vec<(String, String, &'static str, PathBuf)> = Vec::new();
    if let Ok(rd) = fs::read_dir(&themes_dir) {
        for entry in rd.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            let format = match ext.to_ascii_lowercase().as_str() {
                "ghostty" | "theme" => "Ghostty",
                "json" | "jsonc" => "VsCodeJson",
                _ => continue,
            };
            println!("cargo:rerun-if-changed={}", path.display());
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let id = slugify(stem);
            let label = format_label(stem);
            entries.push((id, label, format, path));
        }
    }

    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let mut seen_ids = BTreeSet::new();
    let mut out = String::new();
    out.push_str("pub const BUNDLED_THEME_SOURCES: &[BundledThemeSource] = &[\n");
    for (id, label, format, path) in entries {
        if !seen_ids.insert(id.clone()) {
            continue;
        }
        let abs = canonical_escape(&path);
        out.push_str(&format!(
            "    BundledThemeSource {{ id: {id:?}, label: {label:?}, format: ThemeFormat::{format}, raw: include_str!(\"{abs}\") }},\n"
        ));
    }
    out.push_str("];\n");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("bundled_themes.rs"), out).expect("write bundled_themes.rs");
}

fn main() {
    bundle_themes();

    println!("cargo:rerun-if-changed=assets/scratchpad.ico");
    println!("cargo:rerun-if-changed=assets/tray/windows-tray-dark.ico");
    println!("cargo:rerun-if-changed=assets/tray/windows-tray-light.ico");
    println!("cargo:rerun-if-changed=assets/scratchpad.rc");
    println!("cargo:rerun-if-changed=../../Cargo.toml");
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    println!("cargo:rerun-if-env-changed=SCRATCHPAD_GIT_SHA");
    emit_git_rerun_hints();

    let meta = collect_version_meta();
    println!("cargo:rustc-env=SCRATCHPAD_VERSION={}", meta.base_version);
    println!(
        "cargo:rustc-env=SCRATCHPAD_DISPLAY_VERSION={}",
        meta.display_version
    );
    println!("cargo:rustc-env=SCRATCHPAD_GIT_SHA={}", meta.git_sha);
    println!(
        "cargo:rustc-env=SCRATCHPAD_GIT_SHORT_SHA={}",
        meta.git_short_sha
    );
    println!("cargo:rustc-env=SCRATCHPAD_GIT_DIRTY={}", meta.git_dirty);
    println!("cargo:rustc-env=SCRATCHPAD_BUILD_TARGET={}", meta.target);
    println!("cargo:rustc-env=SCRATCHPAD_BUILD_PROFILE={}", meta.profile);

    #[cfg(windows)]
    compile_windows_resources(&meta);
}

fn collect_version_meta() -> BuildVersionMeta {
    let base_version = env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    let (major, minor, patch) = parse_semver_triplet(&base_version);
    let target = env::var("TARGET").unwrap_or_else(|_| "unknown".to_owned());
    let profile = env::var("PROFILE").unwrap_or_else(|_| "unknown".to_owned());

    let env_sha = env::var("SCRATCHPAD_GIT_SHA")
        .or_else(|_| env::var("GITHUB_SHA"))
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()));

    let git_sha = env_sha
        .or_else(|| git_output(&["rev-parse", "HEAD"]))
        .unwrap_or_else(|| "unknown".to_owned());
    let git_short_sha = if git_sha.len() >= 7 && git_sha != "unknown" {
        git_sha[..7].to_owned()
    } else {
        git_sha.clone()
    };

    let git_dirty = git_output(&["status", "--porcelain"])
        .map(|s| !s.is_empty())
        .unwrap_or_else(|| env::var("CI").is_err());

    let build_meta = if git_dirty {
        format!("{git_short_sha}.dirty")
    } else {
        git_short_sha.clone()
    };
    let display_version = format!("{base_version}+{build_meta}");
    let comments = format!("commit={git_sha} target={target} profile={profile} dirty={git_dirty}");

    BuildVersionMeta {
        major,
        minor,
        patch,
        base_version,
        display_version,
        git_sha,
        git_short_sha,
        git_dirty,
        target,
        profile,
        comments,
    }
}

fn parse_semver_triplet(ver: &str) -> (u16, u16, u16) {
    let core = ver
        .split_once('+')
        .map_or(ver, |(v, _)| v)
        .split_once('-')
        .map_or(ver, |(v, _)| v);
    let mut parts = core.split('.');
    let major = parts
        .next()
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("invalid CARGO_PKG_VERSION major: {ver}"));
    let minor = parts
        .next()
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("invalid CARGO_PKG_VERSION minor: {ver}"));
    let patch = parts
        .next()
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("invalid CARGO_PKG_VERSION patch: {ver}"));
    assert!(
        parts.next().is_none(),
        "unexpected extra version components in {ver}"
    );
    (major, minor, patch)
}

fn git_output(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let s = String::from_utf8(output.stdout).ok()?;
    Some(s.trim().to_owned())
}

fn emit_git_rerun_hints() {
    if let Some(head_path) = git_output(&["rev-parse", "--git-path", "HEAD"]) {
        println!("cargo:rerun-if-changed={head_path}");
        if let Ok(head_contents) = fs::read_to_string(Path::new(&head_path))
            && let Some(ref_name) = head_contents.trim().strip_prefix("ref: ")
            && let Some(ref_path) = git_output(&["rev-parse", "--git-path", ref_name])
        {
            println!("cargo:rerun-if-changed={ref_path}");
        }
    }
    if let Some(packed_refs) = git_output(&["rev-parse", "--git-path", "packed-refs"]) {
        println!("cargo:rerun-if-changed={packed_refs}");
    }
    if let Some(index_path) = git_output(&["rev-parse", "--git-path", "index"]) {
        println!("cargo:rerun-if-changed={index_path}");
    }
}

#[cfg(windows)]
fn escape_c_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if c.is_ascii() && !c.is_ascii_control() => out.push(c),
            _ => out.push(' '),
        }
    }
    out
}

#[cfg(windows)]
fn compile_windows_resources(meta: &BuildVersionMeta) {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let header_path = out_dir.join("version_macros.h");
    let res_path = out_dir.join("scratchpad.res");
    let rc_path = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("scratchpad.rc");

    // Keep numeric build field 0 so prereleases (0.1.0-rc.1) never outrank final (0.1.0).
    let header = format!(
        "#define SP_VER_MAJOR {}\n\
         #define SP_VER_MINOR {}\n\
         #define SP_VER_PATCH {}\n\
         #define SP_VER_BUILD 0\n\
         #define SP_COMPANY_NAME_STR \"Scratchpad\"\n\
         #define SP_FILE_DESCRIPTION_STR \"Scratchpad - Instant Markdown Scratchpad\"\n\
         #define SP_FILE_VERSION_STR \"{}\"\n\
         #define SP_INTERNAL_NAME_STR \"scratchpad\"\n\
         #define SP_LEGAL_COPYRIGHT_STR \"MIT OR Apache-2.0\"\n\
         #define SP_ORIGINAL_FILENAME_STR \"scratchpad.exe\"\n\
         #define SP_PRODUCT_NAME_STR \"Scratchpad\"\n\
         #define SP_PRODUCT_VERSION_STR \"{}\"\n\
         #define SP_COMMENTS_STR \"{}\"\n",
        meta.major,
        meta.minor,
        meta.patch,
        escape_c_string(&meta.display_version),
        escape_c_string(&meta.display_version),
        escape_c_string(&meta.comments),
    );
    fs::write(&header_path, header).expect("write version_macros.h");

    let rc_exe = find_rc_exe().expect("Windows SDK rc.exe not found");
    let status = Command::new(&rc_exe)
        .arg("/nologo")
        .arg("/I")
        .arg(&out_dir)
        .arg("/fo")
        .arg(&res_path)
        .arg(&rc_path)
        .status()
        .expect("failed to invoke rc.exe");
    assert!(status.success(), "rc.exe failed with {status}");
    println!("cargo:rustc-link-arg-bins={}", res_path.display());
    // Restrict static DLL import search to System32 to block DLL planting in user-writable install dir.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
}

#[cfg(windows)]
fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(output) = Command::new("rc.exe").arg("/?").output()
        && output.status.success()
    {
        return Some(PathBuf::from("rc.exe"));
    }
    let kits = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut candidates: Vec<PathBuf> = fs::read_dir(&kits)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path().join("x64").join("rc.exe"))
        .filter(|p| p.is_file())
        .collect();
    candidates.sort();
    candidates.pop()
}
