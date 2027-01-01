use std::collections::BTreeSet;

/// Declared actions tracked for E2E parity against `view/keymap.rs`.
pub const TRACKED_SCRATCHPAD_ACTIONS: &[&str] = &[
    "Backspace",
    "Delete",
    "BackspaceWord",
    "DeleteWord",
    "Enter",
    "SoftBreak",
    "MoveLeft",
    "MoveRight",
    "MoveWordLeft",
    "MoveWordRight",
    "MoveUp",
    "MoveDown",
    "SelectLeft",
    "SelectRight",
    "SelectWordLeft",
    "SelectWordRight",
    "SelectUp",
    "SelectDown",
    "LineStart",
    "LineEnd",
    "SelectLineStart",
    "SelectLineEnd",
    "DocStart",
    "DocEnd",
    "SelectAll",
    "ToggleBold",
    "ToggleItalic",
    "ToggleStrike",
    "ToggleCode",
    "ToggleCodeBlock",
    "ClearFormatting",
    "Heading1",
    "Heading2",
    "Heading3",
    "Heading4",
    "Heading5",
    "Heading6",
    "Paragraph",
    "BulletList",
    "NumberedList",
    "Checklist",
    "ToggleChecklistOrOpenLink",
    "JumpBackFootnote",
    "Blockquote",
    "Indent",
    "Outdent",
    "MoveLineUp",
    "MoveLineDown",
    "DeleteLine",
    "Undo",
    "Redo",
    "Copy",
    "Cut",
    "Paste",
    "PasteRaw",
    "CopyAllMarkdown",
    "CopyAllPlain",
    "ClearTab",
    "OpenFind",
    "OpenLinkPill",
    "OpenSettings",
    "EscapeAction",
    "DismissWindow",
    "TogglePin",
    "NewTab",
    "CloseTab",
    "RenameTab",
    "MoveTabLeft",
    "MoveTabRight",
    "Tab1",
    "Tab2",
    "Tab3",
    "Tab4",
    "Tab5",
    "Tab6",
    "Tab7",
    "Tab8",
    "Tab9",
    "NextTab",
    "PrevTab",
    "QuitApp",
];

/// Declared actions tracked for E2E parity against `settings_view.rs`.
pub const TRACKED_SETTINGS_ACTIONS: &[&str] = &["CloseSettings"];

/// Declared variants tracked for E2E parity against `SettingsSection`.
pub const TRACKED_SETTINGS_SECTIONS: &[&str] = &[
    "General",
    "Permissions",
    "Typography",
    "Appearance",
    "Sync",
    "ShortcutsPrivacy",
    "Updates",
];

/// Declared variants tracked for E2E parity against `UpdateState`.
pub const TRACKED_UPDATE_STATES: &[&str] = &[
    "Idle",
    "Checking",
    "UpToDate",
    "UpdateAvailable",
    "Downloading",
    "Verifying",
    "ReadyToInstall",
    "Installing",
    "JustUpdated",
    "Error",
];

fn extract_actions_list(src: &str, namespace: &str) -> BTreeSet<String> {
    let needle = "actions!(";
    let mut search = src;
    while let Some(pos) = search.find(needle) {
        let after = &search[pos + needle.len()..];
        if after.trim_start().starts_with(namespace)
            && let Some(bracket_open) = after.find('[')
            && let Some(bracket_close) = after[bracket_open..].find(']')
        {
            let body = &after[bracket_open + 1..bracket_open + bracket_close];
            return body
                .lines()
                .map(|l| l.split("//").next().unwrap_or(""))
                .collect::<Vec<_>>()
                .join("\n")
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
        }
        search = after;
    }
    panic!("could not locate actions!({namespace}, [...])");
}

fn extract_bound_actions_from_slice(slice: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut cursor = slice;
    while let Some(pos) = cursor.find("KeyBinding::new(") {
        let after = &cursor[pos + "KeyBinding::new(".len()..];
        let Some(close) = after.find(')') else {
            break;
        };
        let inner = &after[..close];
        let after_key = inner
            .trim_start()
            .strip_prefix('"')
            .and_then(|s| s.split_once('"'))
            .map(|(_, rest)| rest.trim_start().trim_start_matches(','));
        if let Some(rest) = after_key
            && let Some(action) = rest.split(',').next().map(str::trim)
            && !action.is_empty()
        {
            out.insert(action.to_owned());
        }
        cursor = &after[close + 1..];
    }
    out
}

fn extract_bound_actions(src: &str, fn_name: &str) -> BTreeSet<String> {
    let start = src
        .find(&format!("pub fn {fn_name}("))
        .unwrap_or_else(|| panic!("missing {fn_name}"));
    let body = &src[start..];
    let end = body.find("\n}").unwrap_or(body.len());
    extract_bound_actions_from_slice(&body[..end])
}

fn extract_os_split_bound_actions(src: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let start = src
        .find("pub fn bind_scratchpad_keys(")
        .expect("missing bind_scratchpad_keys");
    let body = &src[start..];
    let end = body.find("\n}").unwrap_or(body.len());
    let fn_body = &body[..end];
    let split = fn_body
        .find("#[cfg(not(target_os = \"macos\"))]")
        .expect("missing #[cfg(not(target_os = \"macos\"))] block in bind_scratchpad_keys");
    (
        extract_bound_actions_from_slice(&fn_body[..split]),
        extract_bound_actions_from_slice(&fn_body[split..]),
    )
}

fn extract_enum_variants(src: &str, enum_name: &str) -> BTreeSet<String> {
    let marker = format!("pub enum {enum_name} {{");
    let start = src
        .find(&marker)
        .unwrap_or_else(|| panic!("missing enum {enum_name}"));
    let body = &src[start + marker.len()..];
    let end = body.find("\n}").unwrap_or(body.len());
    let mut variants = BTreeSet::new();
    let mut depth = 0usize;
    for raw_line in body[..end].lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("//") || line.starts_with('#') {
            continue;
        }
        if depth == 0 {
            let head = line.split(['{', '(', ',', ' ']).next().unwrap_or("").trim();
            if !head.is_empty()
                && head.as_bytes()[0].is_ascii_uppercase()
                && head.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                variants.insert(head.to_owned());
            }
        }
        for b in line.bytes() {
            if b == b'{' {
                depth += 1;
            } else if b == b'}' {
                depth = depth.saturating_sub(1);
            }
        }
    }
    variants
}

fn assert_sets_match(label: &str, actual: &BTreeSet<String>, covered: &[&str]) {
    let cov: BTreeSet<String> = covered.iter().map(|s| (*s).to_owned()).collect();
    let missing: Vec<&String> = actual.difference(&cov).collect();
    let stale: Vec<&String> = cov.difference(actual).collect();
    assert!(
        missing.is_empty() && stale.is_empty(),
        "E2E coverage drift detected for {label}!\n  missing from E2E manifest: {missing:?}\n  stale in E2E manifest:     {stale:?}"
    );
}

#[test]
fn coverage_guard_scratchpad_actions_match_keymap() {
    let src = include_str!("../../src/view/keymap.rs");
    let declared = extract_actions_list(src, "scratchpad");
    let (mac_bound, other_bound) = extract_os_split_bound_actions(src);
    let mac_missing: Vec<&String> = declared.difference(&mac_bound).collect();
    let other_missing: Vec<&String> = declared.difference(&other_bound).collect();
    assert!(
        mac_missing.is_empty() && other_missing.is_empty(),
        "declared scratchpad actions missing keybinding:\n  macOS: {mac_missing:?}\n  Windows/Linux: {other_missing:?}"
    );
    assert_sets_match("scratchpad actions", &declared, TRACKED_SCRATCHPAD_ACTIONS);
}

#[test]
fn coverage_guard_settings_actions_match_keymap() {
    let src = include_str!("../../src/settings_view.rs");
    let declared = extract_actions_list(src, "scratchpad_settings");
    let bound = extract_bound_actions(src, "bind_settings_keys");
    let unbound: Vec<&String> = declared.difference(&bound).collect();
    assert!(
        unbound.is_empty(),
        "declared settings actions without keybinding: {unbound:?}"
    );
    assert_sets_match("settings actions", &declared, TRACKED_SETTINGS_ACTIONS);
}

#[test]
fn coverage_guard_settings_sections_and_update_states() {
    let settings_src = include_str!("../../src/settings_view.rs");
    let sections = extract_enum_variants(settings_src, "SettingsSection");
    assert_sets_match("SettingsSection", &sections, TRACKED_SETTINGS_SECTIONS);

    let update_src = include_str!("../../../scratchpad-platform/src/update/mod.rs");
    let states = extract_enum_variants(update_src, "UpdateState");
    assert_sets_match("UpdateState", &states, TRACKED_UPDATE_STATES);
}

#[test]
fn privacy_panic_hook_logs_only_location() {
    let main_src = include_str!("../../src/main.rs");
    let hook_start = main_src
        .find("fn install_privacy_panic_hook()")
        .expect("missing install_privacy_panic_hook");
    let hook_end = main_src[hook_start..]
        .find("\n}")
        .expect("unterminated install_privacy_panic_hook");
    let hook_body = &main_src[hook_start..hook_start + hook_end];
    assert!(
        hook_body.contains("info") && hook_body.contains(".location()"),
        "privacy panic hook must report source location"
    );
    assert!(
        !hook_body.contains("payload") && !hook_body.contains("message("),
        "privacy panic hook must never print panic payload or message"
    );
}
