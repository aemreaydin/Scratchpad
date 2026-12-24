use std::process::Command;

#[test]
fn binary_reports_version_flag() {
    let bin = env!("CARGO_BIN_EXE_scratchpad");
    for flag in ["--version", "-V"] {
        let out = Command::new(bin)
            .arg(flag)
            .output()
            .unwrap_or_else(|e| panic!("failed to run {bin} {flag}: {e}"));
        assert!(
            out.status.success(),
            "{flag} exited with {:?}: stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        let expected_ver = env!("CARGO_PKG_VERSION");
        assert!(
            stdout.contains("scratchpad") && stdout.contains(expected_ver),
            "unexpected {flag} output: {stdout:?}"
        );
    }
}

#[test]
fn binary_rejects_missing_data_dir_value() {
    let bin = env!("CARGO_BIN_EXE_scratchpad");
    let out = Command::new(bin)
        .arg("--data-dir")
        .output()
        .expect("failed to run binary with missing --data-dir arg");
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("--data-dir requires"),
        "unexpected stderr: {stderr:?}"
    );
}
