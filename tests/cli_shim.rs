#![cfg(unix)]

use std::{fs, path::Path, process::Command};

fn make_exec(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn cli_shim_end_to_end_forwards_args_isolates_env_and_guards_depth() {
    let dir = tempfile::tempdir().unwrap();
    let _kc_guard = trogdor::profiles::IsolatedKeychainGuard::new(dir.path());
    let root = dir.path().canonicalize().unwrap();
    let data = root.join("data");
    let real_bin = root.join("real-bin");
    // Store-managed profile directories under <data>/profiles/<id> pass containment against real OS home.
    let claude_work = data.join("profiles/claude-work");
    let agy_iso = data.join("profiles/agy-alt");
    let agy_iso_cfg = agy_iso.join(".gemini/antigravity-cli");
    let custom_home = root.join("caller-custom-home");
    fs::create_dir_all(&claude_work).unwrap();
    fs::create_dir_all(&agy_iso_cfg).unwrap();
    fs::create_dir_all(&real_bin).unwrap();
    fs::create_dir_all(&custom_home).unwrap();

    // Fake `claude` printing CLAUDE_CONFIG_DIR + all argv verbatim + exiting 42
    make_exec(
        &real_bin.join("claude"),
        "#!/bin/sh\nprintf 'CFG=%s\\n' \"$CLAUDE_CONFIG_DIR\"\nfor a in \"$@\"; do printf 'ARG=%s\\n' \"$a\"; done\nexit 42\n",
    );
    // Fake `agy` printing HOME + AGY_CLI_FORCE_FILE_TOKEN_STORAGE + AGY_CONFIG_DIR + ANTIGRAVITY_APP_DATA_DIR
    make_exec(
        &real_bin.join("agy"),
        "#!/bin/sh\nprintf 'HOME=%s\\nFORCE=%s\\nAGYCFG=%s\\nAPPDATA=%s\\n' \"$HOME\" \"$AGY_CLI_FORCE_FILE_TOKEN_STORAGE\" \"$AGY_CONFIG_DIR\" \"$ANTIGRAVITY_APP_DATA_DIR\"\n",
    );

    let bin = env!("CARGO_BIN_EXE_trogdor");
    let os_home = trogdor::shim::os_home_dir().expect("os home dir");
    let test_path = format!("{}:/usr/bin:/bin", real_bin.display());

    // 1. Set system defaults via `trogdor shims use`
    let use_claude = Command::new(bin)
        .env("HOME", &os_home)
        .env("PATH", &test_path)
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shims",
            "use",
            "claude",
            "private:claude:claude-work",
            "--env-home",
            claude_work.to_str().unwrap(),
            "--label",
            "Claude Work",
        ])
        .output()
        .unwrap();
    assert!(
        use_claude.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&use_claude.stderr)
    );

    let use_agy = Command::new(bin)
        .env("HOME", &os_home)
        .env("PATH", &test_path)
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shims",
            "use",
            "agy",
            "private:antigravity:agy-alt",
            "--env-home",
            agy_iso.to_str().unwrap(),
            "--label",
            "Alt AGY",
        ])
        .output()
        .unwrap();
    assert!(
        use_agy.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&use_agy.stderr)
    );

    // 2. Execute `trogdor shim claude -- --help --data-dir bogus -- -v` and verify verbatim passthrough + exit 42
    let out_claude = Command::new(bin)
        .env("HOME", &os_home)
        .env("PATH", &test_path)
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("TROGDOR_BYPASS_SHIM")
        .env_remove("TROGDOR_SHIM_PINNED_TOOL")
        .env_remove("TROGDOR_SHIM_DEPTH")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "claude",
            "--",
            "--help",
            "--data-dir",
            "bogus",
            "--",
            "-v",
        ])
        .output()
        .unwrap();
    assert_eq!(out_claude.status.code(), Some(42));
    let stdout = String::from_utf8_lossy(&out_claude.stdout);
    assert!(
        stdout.contains(&format!("CFG={}", claude_work.display())),
        "{stdout}"
    );
    assert!(stdout.contains("ARG=--help\n"), "{stdout}");
    assert!(stdout.contains("ARG=--data-dir\n"), "{stdout}");
    assert!(stdout.contains("ARG=bogus\n"), "{stdout}");
    assert!(stdout.contains("ARG=--\n"), "{stdout}");
    assert!(stdout.contains("ARG=-v\n"), "{stdout}");

    // 3. Execute `trogdor shim agy --` under normal OS HOME with a poisoned parent
    // ANTIGRAVITY_APP_DATA_DIR and verify isolated HOME + AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1 + overridden APPDATA
    let out_agy = Command::new(bin)
        .env("HOME", &os_home)
        .env("PATH", &test_path)
        .env(
            "ANTIGRAVITY_APP_DATA_DIR",
            os_home.join(".gemini/antigravity-cli"),
        )
        .env_remove("AGY_CONFIG_DIR")
        .env_remove("AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
        .env_remove("TROGDOR_BYPASS_SHIM")
        .env_remove("TROGDOR_SHIM_PINNED_TOOL")
        .env_remove("TROGDOR_SHIM_DEPTH")
        .args(["--data-dir", data.to_str().unwrap(), "shim", "agy", "--"])
        .output()
        .unwrap();
    assert!(out_agy.status.success());
    let agy_out = String::from_utf8_lossy(&out_agy.stdout);
    assert!(
        agy_out.contains(&format!("HOME={}", agy_iso.display())),
        "{agy_out}"
    );
    assert!(agy_out.contains("FORCE=1\n"), "{agy_out}");
    assert!(
        agy_out.contains(&format!("AGYCFG={}/.gemini/config\n", agy_iso.display())),
        "{agy_out}"
    );
    assert!(
        agy_out.contains(&format!(
            "APPDATA={}/.gemini/antigravity-cli\n",
            agy_iso.display()
        )),
        "{agy_out}"
    );

    // 4. Explicit caller HOME override MUST bypass shim silently without clobbering HOME or warning!
    let out_custom_home = Command::new(bin)
        .env("HOME", &custom_home)
        .env("PATH", &test_path)
        .env_remove("AGY_CONFIG_DIR")
        .env_remove("AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
        .env_remove("TROGDOR_BYPASS_SHIM")
        .env_remove("TROGDOR_SHIM_PINNED_TOOL")
        .env_remove("TROGDOR_SHIM_DEPTH")
        .args(["--data-dir", data.to_str().unwrap(), "shim", "agy", "--"])
        .output()
        .unwrap();
    assert!(out_custom_home.status.success());
    assert!(
        out_custom_home.stderr.is_empty(),
        "unexpected stderr: {}",
        String::from_utf8_lossy(&out_custom_home.stderr)
    );
    let custom_out = String::from_utf8_lossy(&out_custom_home.stdout);
    assert!(
        custom_out.contains(&format!("HOME={}", custom_home.display())),
        "{custom_out}"
    );

    // 5. Depth limit, numeric overflow (256), and non-numeric ("evil") all fail closed with exit 126
    for bad_depth in ["16", "256", "evil", "-1"] {
        let out_loop = Command::new(bin)
            .env("HOME", &os_home)
            .env("PATH", &test_path)
            .env("TROGDOR_SHIM_DEPTH", bad_depth)
            .args(["--data-dir", data.to_str().unwrap(), "shim", "claude", "--"])
            .output()
            .unwrap();
        assert_eq!(
            out_loop.status.code(),
            Some(126),
            "bad TROGDOR_SHIM_DEPTH={bad_depth} must fail closed with 126"
        );
    }

    // 6. `trogdor shims status --json` & `clear` work cleanly
    let status_out = Command::new(bin)
        .env("HOME", &os_home)
        .env("PATH", &test_path)
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shims",
            "status",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(status_out.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&status_out.stdout).unwrap();
    assert_eq!(parsed["tools"].as_array().unwrap().len(), 5);

    let clear_out = Command::new(bin)
        .env("HOME", &os_home)
        .env("PATH", &test_path)
        .args(["--data-dir", data.to_str().unwrap(), "shims", "clear"])
        .output()
        .unwrap();
    assert!(clear_out.status.success());

    // 7. `trogdor shims status --json` ignores manipulated $HOME and $XDG_DATA_HOME and anchors
    //    `shims_dir` strictly to the real OS home (`os_home/.trogdor/shims`).
    let poisoned_status = Command::new(bin)
        .env("HOME", &custom_home)
        .env("XDG_DATA_HOME", root.join("poisoned-xdg"))
        .env("PATH", &test_path)
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shims",
            "status",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(poisoned_status.status.success());
    let poisoned_json: serde_json::Value = serde_json::from_slice(&poisoned_status.stdout).unwrap();
    assert_eq!(
        poisoned_json["shims_dir"].as_str(),
        Some(
            trogdor::shim::shims_dir(&os_home)
                .to_string_lossy()
                .as_ref()
        ),
        "Commands::Shims must resolve home via os_home_dir(), ignoring manipulated $HOME"
    );
}

/// Maestro's non-interactive agy argv. The shim must exec the real binary with
/// those arguments unchanged: stdout is only the child's bytes, stderr stays
/// empty, the exit code is the child's, and a poisoned parent
/// `ANTIGRAVITY_APP_DATA_DIR` is replaced by the saved profile.
#[cfg(unix)]
#[test]
fn maestro_agy_stream_json_stdout_is_child_bytes_and_app_data_is_overridden() {
    let dir = tempfile::tempdir().unwrap();
    let _kc_guard = trogdor::profiles::IsolatedKeychainGuard::new(dir.path());
    let root = dir.path().canonicalize().unwrap();
    let data = root.join("data");
    let real_bin = root.join("real-bin");
    let agy_iso = data.join("profiles/agy-alt");
    let agy_iso_cfg = agy_iso.join(".gemini/antigravity-cli");
    fs::create_dir_all(&agy_iso_cfg).unwrap();
    fs::create_dir_all(&real_bin).unwrap();
    make_exec(
        &real_bin.join("agy"),
        "#!/bin/sh\nprintf '%s\\n' \"$@\"\nprintf 'APPDATA=%s\\n' \"$ANTIGRAVITY_APP_DATA_DIR\"\nexit 9\n",
    );

    let bin = env!("CARGO_BIN_EXE_trogdor");
    let os_home = trogdor::shim::os_home_dir().expect("os home dir");
    let test_path = format!("{}:/usr/bin:/bin", real_bin.display());
    let use_agy = Command::new(bin)
        .env("HOME", &os_home)
        .env("PATH", &test_path)
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shims",
            "use",
            "agy",
            "private:antigravity:agy-alt",
            "--env-home",
            agy_iso.to_str().unwrap(),
            "--label",
            "Alt AGY",
        ])
        .output()
        .unwrap();
    assert!(
        use_agy.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&use_agy.stderr)
    );

    let poisoned = root.join("poisoned-parent-app-data");
    let out = Command::new(bin)
        .env("HOME", &os_home)
        .env("PATH", &test_path)
        .env("ANTIGRAVITY_APP_DATA_DIR", &poisoned)
        .env_remove("AGY_CONFIG_DIR")
        .env_remove("AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
        .env_remove("TROGDOR_BYPASS_SHIM")
        .env_remove("TROGDOR_SHIM_PINNED_TOOL")
        .env_remove("TROGDOR_SHIM_DEPTH")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "agy",
            "--",
            "--output-format",
            "stream-json",
            "-p",
            "hi",
        ])
        .output()
        .unwrap();

    let isolated = agy_iso.join(".gemini/antigravity-cli");
    let expected = format!(
        "--output-format\nstream-json\n-p\nhi\nAPPDATA={}\n",
        isolated.display()
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout, expected, "shim added or dropped stdout bytes");
    assert!(
        out.stderr.is_empty(),
        "stderr must stay empty, got {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(9));
}
