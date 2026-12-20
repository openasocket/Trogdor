use std::process::Command;

#[test]
fn custom_data_directory_does_not_bypass_crew_ownership() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("crew");
    std::fs::create_dir(&config).unwrap();
    std::fs::write(config.join("registry.json"), "{}").unwrap();
    let root = dir.path().join("private");
    let out = Command::new(env!("CARGO_BIN_EXE_trogdor"))
        .env("CREW_CONFIG_DIR", &config)
        .arg("--data-dir")
        .arg(&root)
        .args(["add", "codex", "one"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("Crew owns routing"));
    assert!(!root.exists());
    assert!(
        cli(&root)
            .env("CREW_CONFIG_DIR", &config)
            .args(["add", "codex", "one"])
            .status()
            .unwrap()
            .success()
    );
}
fn cli(root: &std::path::Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_trogdor"));
    c.arg("--standalone").arg("--data-dir").arg(root);
    c
}

#[test]
fn update_check_refuses_a_demo_store_and_install_requires_yes_off_a_tty() {
    let demo = tempfile::tempdir().unwrap();
    let demo_root = demo.path().canonicalize().unwrap();
    trogdor::store::Store::open(&demo_root)
        .unwrap()
        .mark_demo()
        .unwrap();
    let check = cli(&demo_root)
        .args(["update", "check", "--json"])
        .output()
        .unwrap();
    assert!(!check.status.success());
    assert!(check.stdout.is_empty());
    assert!(String::from_utf8_lossy(&check.stderr).contains("demonstration"));

    let live = tempfile::tempdir().unwrap();
    let live_root = live.path().canonicalize().unwrap();
    trogdor::store::Store::open(&live_root).unwrap();
    let install = cli(&live_root)
        .args(["update", "install"])
        .output()
        .unwrap();
    assert!(!install.status.success());
    let err = String::from_utf8_lossy(&install.stderr);
    assert!(err.contains("--yes"), "{err}");
    assert!(!live_root.join("updates").exists());
}
#[test]
fn onboarding_policy_and_empty_route_exit_code() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    let empty = cli(&root).arg("status").output().unwrap();
    assert!(empty.status.success());
    let onboarding = trogdor::profiles::cli_command(
        std::path::Path::new(env!("CARGO_BIN_EXE_trogdor")),
        &root,
        &["add", "codex", "personal"],
    );
    assert!(
        String::from_utf8(empty.stdout)
            .unwrap()
            .contains(&onboarding)
    );
    assert!(
        cli(&root)
            .args(["add", "codex", "personal"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        cli(&root)
            .args(["policy", "--window", "weekly", "--threshold", "80"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let s = cli(&root).args(["status", "--json"]).output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&s.stdout).unwrap();
    assert_eq!(v["policy"]["window_thresholds"]["weekly"], 80.);
    let out = cli(&root)
        .args(["run", "codex", "--dry-run"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(75));
    assert!(out.stdout.is_empty());
    assert!(
        cli(&root)
            .args(["run", "codex", "--account", "personal", "--dry-run"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        trogdor::store::Store::open(&root)
            .unwrap()
            .snapshot(trogdor::now_ms())
            .unwrap()
            .events
            .is_empty()
    );
}
#[test]
fn monitor_is_exclusive_and_once_releases_lock() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    let s = trogdor::store::Store::open(&root).unwrap();
    let lock = trogdor::service::lock(&s).unwrap();
    assert!(
        !cli(&root)
            .args(["monitor", "--once"])
            .output()
            .unwrap()
            .status
            .success()
    );
    drop(lock);
    assert!(
        cli(&root)
            .args(["monitor", "--once"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(!s.snapshot(trogdor::now_ms()).unwrap().service_running());
}
#[tokio::test]
async fn detached_monitor_acknowledges_start_and_stop() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    let mut start = tokio::process::Command::from(cli(&root));
    start.arg("start").kill_on_drop(true);
    let result = tokio::time::timeout(std::time::Duration::from_secs(15), start.output()).await;
    let s = trogdor::store::Store::open(&root).unwrap();
    if result.is_err() {
        let _ = trogdor::service::stop(&s);
    }
    let out = result
        .expect("start retained a pipe or did not exit within 15 seconds")
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let running = s.snapshot(trogdor::now_ms()).unwrap().service_running();
    let mut stop = tokio::process::Command::from(cli(&root));
    stop.arg("stop").kill_on_drop(true);
    let stopped = tokio::time::timeout(std::time::Duration::from_secs(15), stop.output())
        .await
        .expect("stop did not exit within 15 seconds")
        .unwrap();
    assert!(stopped.status.success());
    assert!(running);
    assert!(!s.snapshot(trogdor::now_ms()).unwrap().service_running());
}
#[test]
fn demo_cannot_invoke_real_providers() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    let s = trogdor::store::Store::open(&root).unwrap();
    trogdor::service::seed_demo(&s).unwrap();
    for args in [
        vec!["run", "codex", "--account", "personal"],
        vec!["login", "personal"],
        vec!["refresh"],
        vec!["monitor", "--once"],
    ] {
        let out = cli(&root).args(args).output().unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("demonstration store"));
    }
}
#[cfg(unix)]
#[test]
fn launch_preserves_stdout_arguments_and_exit_without_retry() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    let bin = root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let fake = bin.join("codex");
    std::fs::write(&fake,"#!/bin/sh\nprintf '%s\\n' \"$CODEX_HOME\" \"${OPENAI_API_KEY-unset}\" \"$@\"\nprintf 'run\\n' >> \"$CODEX_HOME/count\"\nexit 42\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        cli(&root)
            .args(["add", "codex", "personal"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let out = cli(&root)
        .env("PATH", &bin)
        .env("OPENAI_API_KEY", "must-be-scrubbed")
        .args([
            "run",
            "codex",
            "--account",
            "personal",
            "--",
            "exec",
            "$(touch bad)",
            "two words",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(42));
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!(
            "{}\nunset\nexec\n$(touch bad)\ntwo words\n",
            root.join("profiles/personal").display()
        )
    );
    assert_eq!(
        std::fs::read_to_string(root.join("profiles/personal/count")).unwrap(),
        "run\n"
    );
    let s = trogdor::store::Store::open(&root).unwrap();
    assert_eq!(
        s.snapshot(trogdor::now_ms()).unwrap().accounts[0].sessions,
        0
    );
}

#[cfg(unix)]
#[test]
fn monitor_and_refresh_never_start_installed_provider_tools() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let _kc_guard = trogdor::profiles::IsolatedKeychainGuard::new(d.path());
    let store = trogdor::store::Store::open(d.path()).unwrap();
    let bin = d.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let marker = d.path().join("provider-was-started");
    for name in ["codex", "claude", "agy", "grok", "copilot"] {
        let path = bin.join(name);
        std::fs::write(
            &path,
            "#!/bin/sh\nprintf invoked > \"$TROGDOR_PROBE_TRAP\"\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    for provider in trogdor::model::Provider::ALL {
        let id = provider.as_str();
        store.add(provider, id, None).unwrap();
        let account = store
            .accounts()
            .unwrap()
            .into_iter()
            .find(|a| a.id == id)
            .unwrap();
        let root = trogdor::profiles::profile_dir(d.path(), &account).unwrap();
        let file = match provider {
            trogdor::model::Provider::Codex => "auth.json",
            trogdor::model::Provider::Claude => ".credentials.json",
            trogdor::model::Provider::Antigravity => {
                ".gemini/antigravity-cli/antigravity-oauth-token"
            }
        };
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "{}").unwrap();
        store.mark_authenticated(id).unwrap();
    }
    for args in [
        vec!["monitor", "--once"],
        vec!["refresh"],
        vec!["monitor", "--once"],
    ] {
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_trogdor"))
            .arg("--data-dir")
            .arg(d.path())
            .arg("--standalone")
            .args(args)
            .env("PATH", &bin)
            .env("TROGDOR_PROBE_TRAP", &marker)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(!marker.exists(), "Monitoring launched a provider process");
    }
    assert!(
        store
            .snapshot(trogdor::now_ms())
            .unwrap()
            .accounts
            .iter()
            .all(|a| a.readiness != trogdor::model::Readiness::Ready)
    );
}
