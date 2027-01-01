use scratchpad_storage::StorageBackend as _;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Duration;

struct DriverProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    artifacts_dir: PathBuf,
    test_name: &'static str,
}

impl DriverProcess {
    fn spawn(data_dir: &std::path::Path, test_name: &'static str) -> Self {
        let bin = env!("CARGO_BIN_EXE_scratchpad");
        let target_root = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("..")
                    .join("..")
                    .join("target")
            });
        let artifacts_dir = target_root.join("e2e-artifacts");
        let mut child = Command::new(bin)
            .arg("--data-dir")
            .arg(data_dir)
            .env("GPUI_KIT_DRIVER", "stdin")
            .env("GPUI_KIT_DRIVER_SIZE", "740x520")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| panic!("failed to spawn {bin}: {e}"));
        let stdin = child.stdin.take().expect("stdin");
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        Self {
            child,
            stdin: Some(stdin),
            stdout,
            artifacts_dir,
            test_name,
        }
    }

    fn send(&mut self, cmd: &str) -> Value {
        let stdin = self.stdin.as_mut().expect("driver stdin closed");
        writeln!(stdin, "{cmd}").expect("write driver command");
        stdin.flush().expect("flush driver command");
        let mut line = String::new();
        let n = self.stdout.read_line(&mut line).expect("read driver reply");
        assert!(n > 0, "driver closed stdout unexpectedly after `{cmd}`");
        let val: Value = serde_json::from_str(line.trim())
            .unwrap_or_else(|e| panic!("invalid JSON reply `{line}` for `{cmd}`: {e}"));
        assert_eq!(
            val.get("ok").and_then(Value::as_bool),
            Some(true),
            "driver command `{cmd}` failed: {val}"
        );
        val
    }

    fn try_screenshot(&mut self, label: &str) {
        let _ = std::fs::create_dir_all(&self.artifacts_dir);
        let path = self
            .artifacts_dir
            .join(format!("{}-{label}.png", self.test_name));
        let Some(stdin) = self.stdin.as_mut() else {
            return;
        };
        if writeln!(
            stdin,
            "screenshot \"{}\"",
            path.display().to_string().replace('\\', "/")
        )
        .is_err()
        {
            return;
        }
        let _ = stdin.flush();
        let mut line = String::new();
        if self.stdout.read_line(&mut line).is_ok()
            && !line.is_empty()
            && cfg!(not(windows))
            && !line.contains("\"ok\":true")
        {
            eprintln!("e2e_driver screenshot warning ({label}): {}", line.trim());
        }
    }

    fn quit_cleanly(mut self) {
        let _ = self.send("quit");
        drop(self.stdin.take());
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            match self.child.try_wait().expect("try_wait") {
                Some(status) => {
                    assert!(status.success(), "driver app exited with {status}");
                    return;
                }
                None if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(25));
                }
                None => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    panic!("driver app did not exit within 10s after quit");
                }
            }
        }
    }
}

impl Drop for DriverProcess {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            if std::thread::panicking() {
                self.try_screenshot("failure");
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[test]
fn live_driver_workflow_security_tabs_settings_and_cold_restart() {
    let dir = tempfile::tempdir().expect("tempdir");

    {
        let mut drv = DriverProcess::spawn(dir.path(), "full_flow");
        let wins = drv.send("windows");
        assert_eq!(wins["windows"].as_array().map(Vec::len), Some(1));
        let main_id = wins["windows"][0]["id"].as_u64().expect("main window id");
        drv.send(&format!("target {main_id}"));
        drv.send("frame 2");

        drv.send("click id:scratchpad-root");
        drv.send("type \"# Driver Note\"");
        drv.send("key enter");
        drv.send("type \"- [ ] ship e2e\"");

        drv.send("key secondary-k");
        drv.send("type \"javascript:alert(1)\"");
        drv.send("key enter");
        let status = drv.send("find id:scratchpad-status-text");
        let status_txt = status["elements"][0]["label"].as_str().unwrap_or("");
        assert_eq!(
            status_txt, "Use an http://, https://, or mailto: link.",
            "Link pill must reject javascript: URL in live driver; got {status}"
        );

        drv.send("key secondary-f");
        drv.send("find id:popover-find");
        drv.send("type \"ship\"");
        drv.send("key escape");

        drv.send("click id:new-tab-btn");
        drv.send("key f2");
        drv.send("key secondary-a");
        drv.send("type \"Second\"");
        drv.send("key enter");
        drv.send("type \"persisted body\"");

        drv.send("click id:settings-btn");
        drv.send("wait 250");
        let wins2 = drv.send("windows");
        assert!(
            wins2["windows"].as_array().is_some_and(|w| w.len() >= 2),
            "expected Settings window to open: {wins2}"
        );
        let settings_id = wins2["windows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["id"].as_u64() != Some(main_id))
            .and_then(|w| w["id"].as_u64())
            .expect("settings window id");
        drv.send(&format!("target {settings_id}"));
        drv.send("find id:scratchpad-settings-root");
        drv.send("click label:General");
        drv.send("find id:toggle-launch-login");
        drv.send("click label:Updates");
        drv.send("find id:updates-status-card");
        drv.send("click label:Appearance");
        drv.send("click id:theme-card-dracula");
        drv.send("key escape");
        drv.send(&format!("target {main_id}"));

        drv.send("wait 250");
        drv.quit_cleanly();
    }

    {
        let mut drv = DriverProcess::spawn(dir.path(), "cold_restart");
        let wins = drv.send("windows");
        assert_eq!(wins["windows"].as_array().map(Vec::len), Some(1));
        drv.send("find id:scratchpad-root");
        let status = drv.send("find id:scratchpad-status-text");
        let footer = status["elements"][0]["label"].as_str().unwrap_or("");
        assert_eq!(
            footer, "2w · 14c",
            "restarted UI should display persisted active tab ('persisted body' = 2w · 14c), got {status}"
        );

        // Live external edit test: modify Second.md on disk while the real app is running
        // and verify VaultWatcher -> SyncService -> ScratchpadView reloads live without restarting.
        std::fs::write(
            dir.path().join("vault/Second.md"),
            "persisted body updated live",
        )
        .expect("write external edit to Second.md");
        drv.send("wait 900");
        let status_after = drv.send("find id:scratchpad-status-text");
        let footer_after = status_after["elements"][0]["label"].as_str().unwrap_or("");
        assert_eq!(
            footer_after, "4w · 27c",
            "live external edit to Second.md should reload in running UI ('persisted body updated live' = 4w · 27c), got {status_after}"
        );
        drv.quit_cleanly();
    }

    let reopened = scratchpad_storage::VaultStorage::open(dir.path()).expect("reopen storage");
    assert!(
        reopened.vault_dir().join("Second.md").exists(),
        "renamed tab should materialize as plain Second.md inside vault"
    );
    assert_eq!(
        reopened.load_metadata().settings.theme_id.as_str(),
        "dracula"
    );
    let tabs = reopened.load_tabs();
    assert_eq!(
        tabs.len(),
        2,
        "expected 2 persisted tabs after cold restart"
    );
    assert!(
        tabs.iter().any(
            |(rec, md)| rec.title.as_deref() == Some("Second") && md.contains("persisted body")
        ),
        "missing renamed Second tab body: {tabs:?}"
    );
    assert!(
        tabs.iter().any(|(_, md)| md.contains("Driver Note")
            && md.contains("ship e2e")
            && !md.contains("javascript:alert")),
        "missing/corrupted first tab markdown: {tabs:?}"
    );
}
