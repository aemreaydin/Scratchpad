use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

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

fn main() {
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

fn canonical_escape(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/").replace('"', "\\\"")
}
