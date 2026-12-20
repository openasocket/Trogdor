#![cfg(unix)]

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use trogdor::{
    now_ms, profiles,
    shim::{self, ShimTool, ToolDefault},
    store::Store,
};

fn executable(path: &Path, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

fn target(store: &Store, tool: ShimTool, id: &str) -> ToolDefault {
    let env_home = store.root.join("profiles").join(id);
    let config_root = match tool {
        ShimTool::Claude | ShimTool::Codex => env_home.clone(),
        _ => env_home.join(tool.native_rel()),
    };
    fs::create_dir_all(&config_root).unwrap();
    ToolDefault {
        account_key: format!("private:{}:{id}", tool.provider_key()),
        label: id.into(),
        env_home: env_home.canonicalize().unwrap(),
        config_root: config_root.canonicalize().unwrap(),
        set_at_ms: now_ms(),
    }
}

fn manifest(store: &Store, tool: ShimTool, target: &ToolDefault) -> String {
    let token = uuid::Uuid::new_v4().to_string();
    let dir = store.root.join("handoffs");
    profiles::private_dir(&dir).unwrap();
    profiles::write_private_new(
        &dir.join(format!("launch-{token}.json")),
        &serde_json::to_vec(&serde_json::json!({
            "token": token, "tool": tool, "target": target,
            "created_at_ms": now_ms(), "expires_at_ms": now_ms() + 300_000
        }))
        .unwrap(),
    )
    .unwrap();
    token
}

fn run(store: &Store, binaries: &Path, token: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_trogdor"));
    cmd.args(["--standalone", "--data-dir"])
        .arg(&store.root)
        .args(["account-exec", token])
        .env("PATH", format!("{}:/usr/bin:/bin", binaries.display()))
        // Simulate Trogdor being launched from a terminal pinned to another account.
        .env("HOME", binaries)
        .env("USERPROFILE", binaries)
        .env("CODEX_HOME", "/wrong/codex")
        .env("CLAUDE_CONFIG_DIR", "/wrong/claude")
        .env("GROK_HOME", "/wrong/grok")
        .env("GEMINI_CLI_HOME", "/wrong/gemini")
        .env("AGY_CONFIG_DIR", "/wrong/agy")
        .env("ANTIGRAVITY_APP_DATA_DIR", "/wrong/agy-data")
        .env("ANTHROPIC_API_KEY", "fake-secret")
        .env("OPENAI_API_KEY", "fake-secret")
        .env("TROGDOR_SHIM_PINNED_TOOL", "claude")
        .env("TROGDOR_SHIM_ACCOUNT", "wrong")
        .env("TROGDOR_BYPASS_SHIM", "1");
    cmd
}

#[test]
fn explicit_launches_scrub_inherited_accounts_for_every_cli_without_changing_defaults() {
    let temp = tempfile::tempdir().unwrap();
    let _kc_guard = trogdor::profiles::IsolatedKeychainGuard::new(temp.path());
    // Hostile characters exercise argument and environment boundaries, never shell expansion.
    let data = temp.path().join("store ' $(touch should-not-exist) ;");
    let store = Store::open(&data).unwrap();
    let binaries = temp.path().join("binaries");
    fs::create_dir(&binaries).unwrap();
    let home = shim::os_home_dir().unwrap();
    for tool in ShimTool::ALL {
        executable(
            &binaries.join(tool.binary_name()),
            "#!/bin/sh\nprintf '%s\\n' \"$HOME\" \"$CODEX_HOME\" \"$CLAUDE_CONFIG_DIR\" \"$AGY_CONFIG_DIR\" \"$ANTIGRAVITY_APP_DATA_DIR\" \"$AGY_CLI_FORCE_FILE_TOKEN_STORAGE\" \"$GROK_HOME\" \"$GEMINI_CLI_HOME\" \"$ANTHROPIC_API_KEY\" \"$OPENAI_API_KEY\" \"$TROGDOR_SHIM_ACCOUNT\"\n",
        );
        let selected = target(&store, tool, &format!("{}-selected", tool.provider_key()));
        let default = target(&store, tool, &format!("{}-default", tool.provider_key()));
        shim::set_default(&store.root, &home, tool, default, None, now_ms()).unwrap();
        let before = fs::read(shim::defaults_path(&store.root)).unwrap();
        let token = manifest(&store, tool, &selected);
        let output = run(&store, &binaries, &token).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let output = String::from_utf8(output.stdout).unwrap();
        let lines: Vec<_> = output.lines().collect();
        assert_eq!(lines.len(), 11);
        let selected_path = selected.env_home.to_str().unwrap();
        match tool {
            ShimTool::Codex => assert_eq!(lines[1], selected_path),
            ShimTool::Claude => assert_eq!(lines[2], selected_path),
            ShimTool::Antigravity => {
                assert_eq!(lines[0], selected_path);
                assert_eq!(
                    lines[3],
                    selected.env_home.join(".gemini/config").to_str().unwrap()
                );
                assert_eq!(lines[4], selected.config_root.to_str().unwrap());
                assert_eq!(lines[5], "1");
            }
            ShimTool::Grok | ShimTool::Gemini => assert_eq!(lines[0], selected_path),
        }
        assert!(lines[6..10].iter().all(|line| line.is_empty()));
        assert_eq!(lines[10], selected.account_key);
        assert_eq!(fs::read(shim::defaults_path(&store.root)).unwrap(), before);
        assert!(
            !run(&store, &binaries, &token)
                .output()
                .unwrap()
                .status
                .success(),
            "token replay must fail"
        );
    }
    assert!(!PathBuf::from("should-not-exist").exists());
}

#[test]
fn two_live_account_instances_stay_pinned_when_future_terminal_default_changes() {
    let temp = tempfile::tempdir().unwrap();
    let _kc_guard = trogdor::profiles::IsolatedKeychainGuard::new(temp.path());
    let store = Store::open(temp.path().join("data")).unwrap();
    let binaries = temp.path().join("binaries");
    fs::create_dir(&binaries).unwrap();
    executable(
        &binaries.join("codex"),
        "#!/bin/sh\nprintf '%s\\n' \"$CODEX_HOME\"\nIFS= read -r finish\nprintf '%s\\n' \"$CODEX_HOME\"\n",
    );
    let tool = ShimTool::Codex;
    let home = shim::os_home_dir().unwrap();
    let first = target(&store, tool, "one");
    let second = target(&store, tool, "two");
    shim::set_default(&store.root, &home, tool, first.clone(), None, now_ms()).unwrap();
    let mut children = Vec::new();
    for account in [&first, &second] {
        let token = manifest(&store, tool, account);
        let mut child = run(&store, &binaries, &token)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), account.env_home.to_str().unwrap());
        children.push((child, stdout, account.env_home.clone()));
    }
    shim::set_default(&store.root, &home, tool, second.clone(), None, now_ms()).unwrap();
    for (mut child, mut stdout, expected) in children {
        child.stdin.take().unwrap().write_all(b"finish\n").unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), expected.to_str().unwrap());
        assert!(child.wait().unwrap().success());
    }
    // An ordinary fresh invocation through the shim reads the newly selected default.
    let output = Command::new(env!("CARGO_BIN_EXE_trogdor"))
        .args(["--data-dir"])
        .arg(&store.root)
        .args(["shim", "codex", "--"])
        .env("PATH", format!("{}:/usr/bin:/bin", binaries.display()))
        .env("HOME", &home)
        .env_remove("CODEX_HOME")
        .env_remove("TROGDOR_SHIM_PINNED_TOOL")
        .env_remove("TROGDOR_BYPASS_SHIM")
        .env_remove("TROGDOR_SHIM_BYPASS")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .next()
            .unwrap(),
        second.env_home.to_str().unwrap()
    );
}
