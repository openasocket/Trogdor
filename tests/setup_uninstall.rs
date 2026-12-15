use std::{fs, process::Command};
use trogdor::{
    setup_wizard::{
        MAX_SETUP_STATE_BYTES, SetupState, UninstallOptions,
        execute_uninstall_at_data_dir_with_home, mark_completed, mark_skipped,
        plan_uninstall_at_data_dir_with_home, read_setup_state, reject_protected_data_dir,
        reset_setup_state, setup_state_path, should_auto_launch_wizard,
    },
    store::Store,
};

#[test]
fn should_auto_launch_wizard_gating_and_state_transitions() {
    let dir = tempfile::tempdir().unwrap();
    let live_root = dir.path().join("live");
    let store = Store::open(&live_root).unwrap();

    // Fresh live store launches wizard only when neither demo nor capture.
    assert!(read_setup_state(&store).unwrap().is_none());
    assert!(should_auto_launch_wizard(&store, false, false));
    assert!(!should_auto_launch_wizard(&store, true, false));
    assert!(!should_auto_launch_wizard(&store, false, true));
    assert!(!should_auto_launch_wizard(&store, true, true));

    // After skip -> false.
    let skipped = mark_skipped(&store, 2).unwrap();
    assert_eq!(skipped.schema_version, 1);
    assert!(skipped.skipped_at_ms.is_some());
    assert!(skipped.completed_at_ms.is_none());
    assert_eq!(skipped.last_step, 2);
    assert!(!should_auto_launch_wizard(&store, false, false));
    assert_eq!(read_setup_state(&store).unwrap(), Some(skipped));

    // Resetting state re-enables first-run wizard.
    reset_setup_state(&store).unwrap();
    assert!(read_setup_state(&store).unwrap().is_none());
    assert!(should_auto_launch_wizard(&store, false, false));

    // In-progress state with both timestamps None still launches wizard.
    let pending = SetupState {
        schema_version: 1,
        completed_at_ms: None,
        skipped_at_ms: None,
        last_step: 1,
        shims_configured: false,
        maestro_configured: false,
    };
    fs::write(
        setup_state_path(&store),
        serde_json::to_vec_pretty(&pending).unwrap(),
    )
    .unwrap();
    assert!(should_auto_launch_wizard(&store, false, false));

    // After complete -> false.
    let completed = mark_completed(&store, 4, true, true).unwrap();
    assert!(completed.completed_at_ms.is_some());
    assert!(completed.skipped_at_ms.is_none());
    assert!(completed.shims_configured);
    assert!(completed.maestro_configured);
    assert_eq!(completed.last_step, 4);
    assert!(!should_auto_launch_wizard(&store, false, false));

    // Demo-seeded store refuses writes and never auto-launches even when is_demo=false.
    let demo_root = dir.path().join("demo");
    let demo_store = Store::open(&demo_root).unwrap();
    trogdor::service::seed_demo(&demo_store).unwrap();
    assert!(!should_auto_launch_wizard(&demo_store, false, false));
    assert!(mark_completed(&demo_store, 1, false, false).is_err());
    assert!(mark_skipped(&demo_store, 1).is_err());
    assert!(reset_setup_state(&demo_store).is_err());
}

#[test]
fn setup_state_refuses_oversized_and_malformed_files() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("store")).unwrap();
    let state_file = setup_state_path(&store);

    // Oversized regular file (> 16 KiB) -> rejected.
    fs::write(&state_file, vec![b' '; MAX_SETUP_STATE_BYTES + 1]).unwrap();
    assert!(read_setup_state(&store).is_err());
    assert!(!should_auto_launch_wizard(&store, false, false));

    // Wrong schema_version -> rejected.
    fs::write(
        &state_file,
        r#"{"schema_version":99,"completed_at_ms":null,"skipped_at_ms":null,"last_step":0,"shims_configured":false,"maestro_configured":false}"#,
    )
    .unwrap();
    assert!(read_setup_state(&store).is_err());

    // Unknown field -> rejected (deny_unknown_fields).
    fs::write(
        &state_file,
        r#"{"schema_version":1,"completed_at_ms":null,"skipped_at_ms":null,"last_step":0,"shims_configured":false,"maestro_configured":false,"extra":true}"#,
    )
    .unwrap();
    assert!(read_setup_state(&store).is_err());
}

#[test]
fn empty_data_dir_and_protected_provider_dirs_never_create_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let claude_dir = home.join(".claude");
    fs::create_dir_all(&claude_dir).unwrap();
    fs::write(claude_dir.join(".credentials.json"), r#"{"keep":true}"#).unwrap();

    // Protected native provider dir is rejected up front without creating state.sqlite3.
    assert!(reject_protected_data_dir(&claude_dir, &home).is_err());
    let err = execute_uninstall_at_data_dir_with_home(
        &claude_dir,
        UninstallOptions {
            dry_run: true,
            purge_defaults: false,
            purge_data: false,
            stop_monitor: true,
        },
        &home,
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("native provider directory"),
        "{err}"
    );
    assert!(!claude_dir.join("state.sqlite3").exists());
    assert_eq!(
        fs::read_to_string(claude_dir.join(".credentials.json")).unwrap(),
        r#"{"keep":true}"#
    );

    // Non-existent home fails closed instead of skipping native dir protection.
    let missing_home = root.join("does-not-exist-home");
    assert!(reject_protected_data_dir(&root.join("data"), &missing_home).is_err());

    // Empty / never-initialized data_dir never creates state.sqlite3 during plan, dry-run, or repeated purge.
    let empty_data = root.join("empty-data");
    fs::create_dir_all(&empty_data).unwrap();
    let dry_opts = UninstallOptions {
        dry_run: true,
        purge_defaults: true,
        purge_data: true,
        stop_monitor: true,
    };
    let plan = plan_uninstall_at_data_dir_with_home(&empty_data, dry_opts, &home);
    assert!(plan.steps.iter().all(|s| !s.will_modify));
    assert!(!empty_data.join("state.sqlite3").exists());

    let dry_out = execute_uninstall_at_data_dir_with_home(&empty_data, dry_opts, &home).unwrap();
    assert!(dry_out.dry_run);
    assert!(!empty_data.join("state.sqlite3").exists());

    let purge_opts = UninstallOptions {
        dry_run: false,
        purge_defaults: false,
        purge_data: true,
        stop_monitor: true,
    };
    let first = execute_uninstall_at_data_dir_with_home(&empty_data, purge_opts, &home).unwrap();
    assert!(!first.dry_run);
    assert!(!empty_data.join("state.sqlite3").exists());
    let second = execute_uninstall_at_data_dir_with_home(&empty_data, purge_opts, &home).unwrap();
    assert!(!second.dry_run);
    assert!(!empty_data.join("state.sqlite3").exists());
}

#[test]
fn cli_uninstall_dry_run_empty_dir_protected_dir_and_setup_status_json() {
    let dir = tempfile::tempdir().unwrap();
    let empty_data = dir.path().join("empty-data");
    fs::create_dir_all(&empty_data).unwrap();
    let bin = env!("CARGO_BIN_EXE_trogdor");

    // 1. CLI setup-status and uninstall --dry-run on an empty --data-dir must NOT create state.sqlite3.
    let empty_status = Command::new(bin)
        .args([
            "--data-dir",
            empty_data.to_str().unwrap(),
            "setup-status",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        empty_status.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&empty_status.stderr)
    );
    assert!(!empty_data.join("state.sqlite3").exists());

    let empty_dry = Command::new(bin)
        .args([
            "--data-dir",
            empty_data.to_str().unwrap(),
            "uninstall",
            "--dry-run",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        empty_dry.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&empty_dry.stderr)
    );
    assert!(!empty_data.join("state.sqlite3").exists());

    // 2. CLI refuses --data-dir ~/.claude without creating state.sqlite3 or mutating ~/.claude.
    if let Some(os_home) = trogdor::shim::os_home_dir() {
        let native_claude = os_home.join(".claude");
        let had_sqlite = native_claude.join("state.sqlite3").exists();
        let refused_claude = Command::new(bin)
            .args([
                "--data-dir",
                native_claude.to_str().unwrap(),
                "uninstall",
                "--dry-run",
            ])
            .output()
            .unwrap();
        assert!(
            !refused_claude.status.success(),
            "expected refusal for ~/.claude; stdout={}",
            String::from_utf8_lossy(&refused_claude.stdout)
        );
        assert_eq!(native_claude.join("state.sqlite3").exists(), had_sqlite);

        let refused_status = Command::new(bin)
            .args([
                "--data-dir",
                native_claude.to_str().unwrap(),
                "setup-status",
            ])
            .output()
            .unwrap();
        assert!(!refused_status.status.success());
        assert_eq!(native_claude.join("state.sqlite3").exists(), had_sqlite);
    }

    // 3. --purge-data without --yes (and without --dry-run) must fail cleanly without touching store.
    let data = dir.path().join("data");
    let store = Store::open(&data).unwrap();
    assert!(data.join("state.sqlite3").is_file());

    let refused = Command::new(bin)
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "uninstall",
            "--purge-data",
        ])
        .output()
        .unwrap();
    assert!(
        !refused.status.success(),
        "expected failure without --yes; stdout={}",
        String::from_utf8_lossy(&refused.stdout)
    );
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("--yes"), "stderr: {stderr}");
    assert!(data.join("state.sqlite3").is_file());

    // 4. --purge-data --dry-run --json succeeds without --yes and mutates nothing.
    let dry = Command::new(bin)
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "uninstall",
            "--purge-data",
            "--dry-run",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        dry.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let dry_json: serde_json::Value = serde_json::from_slice(&dry.stdout).unwrap();
    assert_eq!(dry_json["dry_run"], true);
    assert!(dry_json["steps"].as_array().unwrap().len() >= 5);
    assert!(data.join("state.sqlite3").is_file());

    // 5. setup-status --json returns structured JSON reflecting store state.
    mark_skipped(&store, 1).unwrap();
    let status = Command::new(bin)
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "setup-status",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&status.stderr)
    );
    let status_json: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status_json["auto_launch_wizard"], false);
    assert_eq!(status_json["setup_state"]["last_step"], 1);
    assert_eq!(status_json["harnesses"].as_array().unwrap().len(), 5);

    // 6. reset-system without --yes (and without --dry-run) must refuse cleanly.
    let reset_refused = Command::new(bin)
        .args(["--data-dir", data.to_str().unwrap(), "reset-system"])
        .output()
        .unwrap();
    assert!(!reset_refused.status.success());
    let reset_err = String::from_utf8_lossy(&reset_refused.stderr);
    assert!(reset_err.contains("--yes"), "stderr: {reset_err}");
    assert!(data.join("state.sqlite3").is_file());

    // 7. reset-system --dry-run --json succeeds without --yes and mutates nothing.
    let reset_dry = Command::new(bin)
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "reset-system",
            "--dry-run",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        reset_dry.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&reset_dry.stderr)
    );
    let reset_json: serde_json::Value = serde_json::from_slice(&reset_dry.stdout).unwrap();
    assert_eq!(reset_json["dry_run"], true);
    assert!(reset_json["steps"].as_array().unwrap().len() >= 7);
    assert!(data.join("state.sqlite3").is_file());
}

#[cfg(windows)]
#[test]
fn windows_harness_setup_refuses_posix_shims_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let store = Store::open(dir.path().join("data")).unwrap();

    let err =
        trogdor::setup_wizard::apply_harness_setup_with_home(&store, &home, None, true, false)
            .unwrap_err();
    assert!(err.to_string().contains("Windows"), "{err}");

    let noop =
        trogdor::setup_wizard::apply_harness_setup_with_home(&store, &home, None, false, false)
            .unwrap();
    assert!(!noop.shims_installed);
    assert!(!noop.maestro_enabled);
}

#[cfg(unix)]
mod unix_tests {
    use super::*;
    use std::{
        os::unix::fs::{PermissionsExt, symlink},
        path::{Path, PathBuf},
    };
    use trogdor::{
        maestro::{
            AGENT_CONFIGS_FILE, MaestroConnection, default_maestro_dir, detect_maestro_shim_status,
        },
        setup_wizard::{
            apply_harness_setup_with_home, execute_uninstall_with_home, plan_uninstall_with_home,
            scan_environment_with_home,
        },
        shim::{
            MasterShimState, PathResolutionState, ShimTool, ToolDefault, set_default, shims_dir,
        },
    };

    fn make_exec(path: &Path, body: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, body).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn setup_state_refuses_symlinks_and_protects_symlinked_native_provider_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let store = Store::open(root.join("store")).unwrap();
        let outside = root.join("outside-secret.json");
        fs::write(&outside, r#"{"keep":"secret"}"#).unwrap();

        let state_file = setup_state_path(&store);
        symlink(&outside, &state_file).unwrap();

        // Every read/write/reset fails closed on a symlinked setup-state.json.
        assert!(read_setup_state(&store).is_err());
        assert!(mark_completed(&store, 1, true, false).is_err());
        assert!(mark_skipped(&store, 1).is_err());
        assert!(reset_setup_state(&store).is_err());
        assert!(!should_auto_launch_wizard(&store, false, false));
        assert_eq!(
            fs::read_to_string(&outside).unwrap(),
            r#"{"keep":"secret"}"#
        );

        // Symlinked native provider dir (~/.claude -> ~/dotfiles/claude): both paths refused.
        let home = root.join("home");
        let dotfiles_claude = root.join("dotfiles/claude");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&dotfiles_claude).unwrap();
        symlink(&dotfiles_claude, home.join(".claude")).unwrap();
        assert!(reject_protected_data_dir(&home.join(".claude"), &home).is_err());
        assert!(reject_protected_data_dir(&dotfiles_claude, &home).is_err());
        assert!(reject_protected_data_dir(&dotfiles_claude.join("nested"), &home).is_err());
    }

    #[test]
    fn apply_harness_setup_and_scan_environment_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.join("home");
        let data = root.join("data");
        let real_bin = root.join("real-bin");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&real_bin).unwrap();
        let store = Store::open(&data).unwrap();

        // Fake trogdor binary and fake real provider CLIs.
        let fake_trogdor = root.join("bin/trogdor");
        make_exec(&fake_trogdor, "#!/bin/sh\nexit 0\n");
        for tool in ["claude", "codex", "agy"] {
            make_exec(&real_bin.join(tool), "#!/bin/sh\nexit 0\n");
        }

        // Existing shell profiles with an older Trogdor block ABOVE Homebrew so repair_shim_path triggers.
        let existing_rc = format!(
            "# user header\nexport EDITOR=vim\n{}\nexport PATH=\"$HOME/.trogdor/shims:$PATH\"\n{}\nexport PATH=\"/opt/homebrew/bin:$PATH\"\n",
            trogdor::shim::RC_MARKER_START,
            trogdor::shim::RC_MARKER_END,
        );
        for rc_path in trogdor::shim::default_rc_targets(&home) {
            fs::write(&rc_path, &existing_rc).unwrap();
        }

        // Existing Maestro dir with a custom codex path and extra settings.
        let maestro_dir = default_maestro_dir(&home);
        fs::create_dir_all(&maestro_dir).unwrap();
        fs::write(
            maestro_dir.join(AGENT_CONFIGS_FILE),
            r#"{
  "configs": {
    "codex": {
      "customPath": "/opt/homebrew/bin/codex",
      "model": "o3"
    }
  }
}
"#,
        )
        .unwrap();

        // Scan before setup.
        let before_path = std::env::join_paths([&real_bin]).unwrap();
        let before = scan_environment_with_home(&store, &home, Some(before_path.as_os_str()));
        assert!(before.posix_shims_supported);
        assert_eq!(before.home_dir.as_deref(), Some(home.as_path()));
        assert!(!before.crew_detected);
        assert!(before.maestro_detected);
        assert!(!before.maestro_shims_enabled);
        assert_eq!(before.harnesses.len(), 5);
        let claude_before = before
            .harnesses
            .iter()
            .find(|h| h.tool == ShimTool::Claude)
            .unwrap();
        assert_eq!(
            claude_before.detected_path.as_deref(),
            Some(real_bin.join("claude").as_path())
        );
        assert_eq!(claude_before.state, PathResolutionState::NotInstalled);

        // Apply guided setup (install shims + wire Maestro).
        let outcome =
            apply_harness_setup_with_home(&store, &home, Some(&fake_trogdor), true, true).unwrap();
        assert!(outcome.shims_installed);
        assert!(outcome.path_repaired);
        assert!(outcome.maestro_enabled);
        assert!(outcome.shell_reload_hint.is_some());
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);

        // Verify shims exist and RC block moved to the end while preserving user lines.
        for tool in ShimTool::ALL {
            assert!(shims_dir(&home).join(tool.binary_name()).is_file());
        }
        for rc_path in trogdor::shim::default_rc_targets(&home) {
            let rc_text = fs::read_to_string(&rc_path).unwrap();
            assert!(rc_text.contains("export EDITOR=vim"));
            assert!(rc_text.contains("export PATH=\"/opt/homebrew/bin:$PATH\""));
            assert!(rc_text.trim_end().ends_with(trogdor::shim::RC_MARKER_END));
        }

        // Re-scan with ~/.trogdor/shims first on PATH.
        let after_path = std::env::join_paths([shims_dir(&home), real_bin.clone()]).unwrap();
        let after = scan_environment_with_home(&store, &home, Some(after_path.as_os_str()));
        assert!(after.maestro_detected);
        assert!(after.maestro_shims_enabled);
        assert_eq!(
            after.shim_status.as_ref().unwrap().master,
            MasterShimState::Active
        );
        for h in &after.harnesses {
            assert_eq!(h.state, PathResolutionState::Shimmed, "{}", h.binary_name);
        }
        let codex_after = after
            .harnesses
            .iter()
            .find(|h| h.tool == ShimTool::Codex)
            .unwrap();
        assert_eq!(
            codex_after.detected_path.as_deref(),
            Some(real_bin.join("codex").as_path())
        );

        // Demo store refuses apply_harness_setup_with_home.
        let demo_store = Store::open(root.join("demo")).unwrap();
        trogdor::service::seed_demo(&demo_store).unwrap();
        assert!(
            apply_harness_setup_with_home(&demo_store, &home, Some(&fake_trogdor), true, false)
                .is_err()
        );
    }

    #[test]
    fn plan_and_execute_uninstall_reverts_cleanly_and_preserves_native_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.join("home");
        let data = root.join("data");
        fs::create_dir_all(&home).unwrap();
        let store = Store::open(&data).unwrap();

        // Create native user provider directories & sentinel credentials that MUST NEVER be touched.
        let native_sentinels: Vec<(PathBuf, &str)> = vec![
            (
                home.join(".claude/.credentials.json"),
                r#"{"claude":"keep"}"#,
            ),
            (home.join(".codex/auth.json"), r#"{"codex":"keep"}"#),
            (
                home.join(".gemini/antigravity-cli/antigravity-oauth-token"),
                r#"{"agy":"keep"}"#,
            ),
            (home.join(".grok/config.json"), r#"{"grok":"keep"}"#),
            (home.join(".antigravity/state.json"), r#"{"ag":"keep"}"#),
        ];
        for (path, body) in &native_sentinels {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, body).unwrap();
        }

        // Create an unrelated shell RC entry.
        let rc_targets = trogdor::shim::default_rc_targets(&home);
        let primary_rc = rc_targets[0].clone();
        fs::write(&primary_rc, "export MY_CUSTOM_VAR=\"keep-me\"\n").unwrap();

        // Seed Maestro with a prior customPath and extra setting.
        let maestro_dir = default_maestro_dir(&home);
        fs::create_dir_all(&maestro_dir).unwrap();
        fs::write(
            maestro_dir.join(AGENT_CONFIGS_FILE),
            r#"{
  "configs": {
    "codex": {
      "customPath": "/opt/homebrew/bin/codex",
      "model": "o3"
    }
  }
}
"#,
        )
        .unwrap();

        // Install shims + connect Maestro + save active default + mark setup completed.
        let fake_trogdor = root.join("bin/trogdor");
        make_exec(&fake_trogdor, "#!/bin/sh\nexit 0\n");
        apply_harness_setup_with_home(&store, &home, Some(&fake_trogdor), true, true).unwrap();
        mark_completed(&store, 4, true, true).unwrap();

        let claude_profile = data.join("profiles/work-claude");
        fs::create_dir_all(&claude_profile).unwrap();
        let desktop_profiles = data.join("desktop-profiles/sample");
        fs::create_dir_all(&desktop_profiles).unwrap();
        fs::write(desktop_profiles.join("meta.json"), "{}").unwrap();
        set_default(
            &data,
            &home,
            ShimTool::Claude,
            ToolDefault {
                account_key: "private:claude:work-claude".into(),
                label: "Work Claude".into(),
                env_home: claude_profile.clone(),
                config_root: claude_profile.clone(),
                set_at_ms: 1000,
            },
            None,
            1000,
        )
        .unwrap();

        // Verify purge_data=true, purge_defaults=false honesty in plan BEFORE mutating.
        let honest_plan = plan_uninstall_with_home(
            &store,
            UninstallOptions {
                dry_run: true,
                purge_defaults: false,
                purge_data: true,
                stop_monitor: true,
            },
            &home,
        );
        let defaults_step = honest_plan
            .steps
            .iter()
            .find(|s| s.id == "purge_defaults")
            .unwrap();
        assert!(defaults_step.will_modify);
        assert!(
            !defaults_step.detail.contains("Preserved"),
            "unexpected detail: {}",
            defaults_step.detail
        );

        // 1. Dry run must mutate NOTHING.
        let dry_opts = UninstallOptions {
            dry_run: true,
            purge_defaults: true,
            purge_data: false,
            stop_monitor: true,
        };
        let plan = plan_uninstall_with_home(&store, dry_opts, &home);
        assert!(plan.preserves_note.contains("~/.claude"));
        assert!(!plan.manual_app_removal_hint.is_empty());
        assert!(
            plan.steps
                .iter()
                .any(|s| s.id == "revert_maestro" && s.will_modify)
        );
        assert!(
            plan.steps
                .iter()
                .any(|s| s.id == "uninstall_shims" && s.will_modify)
        );
        assert!(
            plan.steps
                .iter()
                .any(|s| s.id == "purge_defaults" && s.will_modify)
        );
        assert!(
            plan.steps
                .iter()
                .any(|s| s.id == "clear_setup_state" && s.will_modify)
        );

        let rc_before_dry = fs::read_to_string(&primary_rc).unwrap();
        let maestro_before_dry = fs::read_to_string(maestro_dir.join(AGENT_CONFIGS_FILE)).unwrap();
        let dry_outcome = execute_uninstall_with_home(&store, dry_opts, &home).unwrap();
        assert!(dry_outcome.dry_run);
        assert!(!dry_outcome.reverted.is_empty());
        assert_eq!(fs::read_to_string(&primary_rc).unwrap(), rc_before_dry);
        assert_eq!(
            fs::read_to_string(maestro_dir.join(AGENT_CONFIGS_FILE)).unwrap(),
            maestro_before_dry
        );
        assert!(setup_state_path(&store).is_file());
        assert!(shims_dir(&home).join("claude").is_file());
        assert!(
            trogdor::shim::read_defaults(&data)
                .unwrap()
                .unwrap()
                .get(ShimTool::Claude)
                .is_some()
        );

        // 2. Full clean revert (purge_defaults=true, purge_data=false).
        let revert_opts = UninstallOptions {
            dry_run: false,
            purge_defaults: true,
            purge_data: false,
            stop_monitor: true,
        };
        let outcome = execute_uninstall_with_home(&store, revert_opts, &home).unwrap();
        assert!(!outcome.dry_run);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        assert!(outcome.shell_reload_hint.is_some());

        // Maestro customPath restored to /opt/homebrew/bin/codex and model preserved.
        let maestro_status = detect_maestro_shim_status(&home, &maestro_dir).unwrap();
        assert_eq!(maestro_status.connection, MaestroConnection::Disconnected);
        let maestro_json: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(maestro_dir.join(AGENT_CONFIGS_FILE)).unwrap(),
        )
        .unwrap();
        assert_eq!(
            maestro_json["configs"]["codex"]["customPath"],
            "/opt/homebrew/bin/codex"
        );
        assert_eq!(maestro_json["configs"]["codex"]["model"], "o3");
        assert!(maestro_json["configs"].get("claude-code").is_none());

        // Shell RC block stripped, unrelated lines preserved.
        let rc_after = fs::read_to_string(&primary_rc).unwrap();
        assert!(!rc_after.contains(trogdor::shim::RC_MARKER_START));
        assert!(!rc_after.contains(trogdor::shim::RC_MARKER_END));
        assert!(rc_after.contains("export MY_CUSTOM_VAR=\"keep-me\""));

        // Shims removed, defaults cleared, setup-state.json removed, store sqlite preserved.
        for tool in ShimTool::ALL {
            assert!(!shims_dir(&home).join(tool.binary_name()).exists());
        }
        assert!(!setup_state_path(&store).exists());
        assert!(
            trogdor::shim::read_defaults(&data)
                .unwrap()
                .unwrap()
                .tools
                .is_empty()
        );
        assert!(data.join("state.sqlite3").is_file());

        // 3. Test purge_data safety: refuses held desktop.lock, refuses top-level symlinked owned dir,
        // removes desktop-profiles, reports defaults honestly when purge_defaults=false,
        // and never follows nested symlinks.
        let unrelated_file = data.join("keep-unrelated.txt");
        fs::write(&unrelated_file, "do-not-delete").unwrap();

        let purge_only_opts = UninstallOptions {
            dry_run: false,
            purge_defaults: false,
            purge_data: true,
            stop_monitor: true,
        };

        // Held desktop.lock MUST block --purge-data fail-closed.
        {
            let _desktop_lock = trogdor::service::desktop_lock(&store).unwrap();
            let err = execute_uninstall_with_home(&store, purge_only_opts, &home).unwrap_err();
            assert!(err.to_string().contains("Trogdor Desktop"), "{err}");
            assert!(data.join("state.sqlite3").is_file());
        }

        // Hostile top-level symlink `handoffs -> ~/.claude` MUST be rejected fail-closed.
        symlink(home.join(".claude"), data.join("handoffs")).unwrap();
        assert!(execute_uninstall_with_home(&store, purge_only_opts, &home).is_err());
        assert!(data.join("state.sqlite3").is_file());
        fs::remove_file(data.join("handoffs")).unwrap();

        // Hostile nested symlink inside profiles/ pointing to ~/.claude/.credentials.json must NOT delete target.
        symlink(
            home.join(".claude/.credentials.json"),
            claude_profile.join("nested-escape"),
        )
        .unwrap();
        let purged = execute_uninstall_with_home(&store, purge_only_opts, &home).unwrap();
        assert!(!purged.dry_run);
        assert!(
            purged
                .reverted
                .iter()
                .any(|line| line.contains("active-defaults.json")),
            "expected honest defaults removal in reverted: {:?}",
            purged.reverted
        );
        assert!(
            !purged
                .skipped
                .iter()
                .any(|line| line.contains("Preserved saved system defaults")),
            "must not claim defaults were preserved when purge_data deletes them: {:?}",
            purged.skipped
        );
        assert!(!data.join("state.sqlite3").exists());
        assert!(!data.join("profiles").exists());
        assert!(!data.join("desktop-profiles").exists());
        assert!(!data.join("active-defaults.json").exists());
        assert_eq!(
            fs::read_to_string(&unrelated_file).unwrap(),
            "do-not-delete"
        );

        // Native provider directories and credentials MUST remain completely intact!
        for (path, expected) in &native_sentinels {
            assert_eq!(
                fs::read_to_string(path).unwrap(),
                *expected,
                "native provider file was modified: {}",
                path.display()
            );
        }
    }

    #[test]
    fn reset_system_reverts_all_multi_account_artifacts_and_preserves_native_single_account() {
        use trogdor::setup_wizard::{
            ResetSystemOptions, claude_keychain_service_for_extra_profile,
            discover_extra_profile_dirs, execute_reset_system_at_data_dir_with_home,
            plan_reset_system_at_data_dir_with_home,
        };

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.join("home");
        let data = root.join("data");
        fs::create_dir_all(&home).unwrap();
        let store = Store::open(&data).unwrap();

        // Native single-account files & dirs that MUST NEVER be touched.
        let native_sentinels: Vec<(PathBuf, &str)> = vec![
            (
                home.join(".claude/.credentials.json"),
                r#"{"claude":"native-keep"}"#,
            ),
            (
                home.join(".claude/projects/real-session.jsonl"),
                "{\"session\":\"keep-me\"}\n",
            ),
            (home.join(".claude.json"), r#"{"oauthAccount":"native"}"#),
            (home.join(".codex/auth.json"), r#"{"codex":"native-keep"}"#),
            (home.join(".grok/config.json"), r#"{"grok":"native-keep"}"#),
            (
                home.join(".gemini/antigravity-cli/antigravity-oauth-token"),
                r#"{"agy":"native-keep"}"#,
            ),
            (
                home.join(".antigravity/state.json"),
                r#"{"ag":"native-keep"}"#,
            ),
        ];
        for (path, body) in &native_sentinels {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, body).unwrap();
        }

        // Extra multi-account folders, including legacy triple-prefixed with a symlink back into native ~/.claude/projects!
        let extra_fyc = home.join(".claude-fyc");
        let extra_triple = home.join(".claude-claude-claude-fyc");
        let extra_codex = home.join(".codex-work");
        let extra_crew = home.join(".crew-homes/antigravity-antigravity-antigravity-extra");
        for d in [&extra_fyc, &extra_triple, &extra_codex, &extra_crew] {
            fs::create_dir_all(d).unwrap();
            fs::write(d.join("marker.json"), "{}").unwrap();
        }
        // Symlink inside extra profile pointing to native ~/.claude/projects MUST NOT delete native projects!
        symlink(home.join(".claude/projects"), extra_triple.join("projects")).unwrap();

        // Keychain helper MUST return None for native ~/.claude and hashed service for extra dirs.
        assert_eq!(
            claude_keychain_service_for_extra_profile(&home.join(".claude"), &home),
            None
        );
        let svc = claude_keychain_service_for_extra_profile(&extra_fyc, &home).unwrap();
        assert!(svc.starts_with("Claude Code-credentials-"));
        assert_ne!(svc, "Claude Code-credentials");

        let discovered = discover_extra_profile_dirs(&home);
        assert_eq!(discovered.len(), 4);

        // Seed shell RC, Maestro config, shims, active defaults, setup state.
        let rc_targets = trogdor::shim::default_rc_targets(&home);
        let primary_rc = rc_targets[0].clone();
        fs::write(&primary_rc, "export KEEP_THIS_LINE=1\n").unwrap();
        let maestro_dir = default_maestro_dir(&home);
        fs::create_dir_all(&maestro_dir).unwrap();
        fs::write(
            maestro_dir.join(AGENT_CONFIGS_FILE),
            r#"{"configs":{"claude":{"customPath":"/opt/homebrew/bin/claude"}}}"#,
        )
        .unwrap();
        let fake_trogdor = root.join("bin/trogdor");
        make_exec(&fake_trogdor, "#!/bin/sh\nexit 0\n");
        apply_harness_setup_with_home(&store, &home, Some(&fake_trogdor), true, true).unwrap();
        mark_completed(&store, 4, true, true).unwrap();

        // Dry run preview mutates nothing.
        let dry_opts = ResetSystemOptions {
            dry_run: true,
            remove_extra_profiles: true,
            remove_extra_keychain: false,
            stop_monitor: true,
            allow_active_desktop: false,
        };
        let plan = plan_reset_system_at_data_dir_with_home(&data, dry_opts, &home);
        assert!(plan.preserves_note.contains("~/.claude"));
        assert!(
            plan.steps
                .iter()
                .any(|s| s.id == "remove_extra_profiles" && s.will_modify)
        );
        let dry_outcome =
            execute_reset_system_at_data_dir_with_home(&data, dry_opts, &home).unwrap();
        assert!(dry_outcome.dry_run);
        assert!(extra_triple.exists());
        assert!(shims_dir(&home).join("claude").exists());

        // Real execution with held desktop.lock succeeds ONLY when allow_active_desktop=true.
        {
            let _lock = trogdor::service::desktop_lock(&store).unwrap();
            let err = execute_reset_system_at_data_dir_with_home(
                &data,
                ResetSystemOptions {
                    dry_run: false,
                    remove_extra_profiles: true,
                    remove_extra_keychain: false,
                    stop_monitor: true,
                    allow_active_desktop: false,
                },
                &home,
            )
            .unwrap_err();
            assert!(err.to_string().contains("Trogdor Desktop"), "{err}");

            let outcome = execute_reset_system_at_data_dir_with_home(
                &data,
                ResetSystemOptions {
                    dry_run: false,
                    remove_extra_profiles: true,
                    remove_extra_keychain: false,
                    stop_monitor: true,
                    allow_active_desktop: true,
                },
                &home,
            )
            .unwrap();
            assert!(!outcome.dry_run);
            assert!(
                outcome
                    .reverted
                    .iter()
                    .any(|r| r.contains("Removed 4 extra profile folder(s)")),
                "{:?}",
                outcome.reverted
            );
        }

        // All extra folders, shims, ~/.trogdor, and Trogdor store files are gone.
        assert!(!extra_fyc.exists());
        assert!(!extra_triple.exists());
        assert!(!extra_codex.exists());
        assert!(!extra_crew.exists());
        assert!(!home.join(".crew-homes").exists());
        assert!(!home.join(".trogdor").exists());
        assert!(!data.join("state.sqlite3").exists());
        assert!(!data.join("setup-state.json").exists());
        assert!(!data.join("active-defaults.json").exists());

        // Unrelated shell RC line and Maestro original customPath restored.
        let rc_after = fs::read_to_string(&primary_rc).unwrap();
        assert!(rc_after.contains("export KEEP_THIS_LINE=1"));
        assert!(!rc_after.contains(trogdor::shim::RC_MARKER_START));
        let maestro_after = fs::read_to_string(maestro_dir.join(AGENT_CONFIGS_FILE)).unwrap();
        assert!(maestro_after.contains("/opt/homebrew/bin/claude"));

        // Every single native single-account file (including symlinked ~/.claude/projects/real-session.jsonl) is 100% intact!
        for (path, expected) in &native_sentinels {
            assert_eq!(
                fs::read_to_string(path).unwrap(),
                *expected,
                "native single-account file was modified: {}",
                path.display()
            );
        }
    }

    #[test]
    fn sqlite_busy_and_corrupt_db_fail_closed_before_any_host_uninstall_or_reset_mutation() {
        use trogdor::setup_wizard::{
            ResetSystemOptions, execute_reset_system_at_data_dir_with_home,
        };

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.join("home");
        let data = root.join("data");
        fs::create_dir_all(&home).unwrap();
        let store = Store::open(&data).unwrap();

        let rc_targets = trogdor::shim::default_rc_targets(&home);
        let primary_rc = rc_targets[0].clone();
        fs::write(&primary_rc, "export KEEP_RC=1\n").unwrap();
        let maestro_dir = default_maestro_dir(&home);
        fs::create_dir_all(&maestro_dir).unwrap();
        fs::write(
            maestro_dir.join(AGENT_CONFIGS_FILE),
            r#"{"configs":{"claude-code":{"customPath":"/opt/homebrew/bin/claude"}}}"#,
        )
        .unwrap();
        let fake_trogdor = root.join("bin/trogdor");
        make_exec(&fake_trogdor, "#!/bin/sh\nexit 0\n");
        apply_harness_setup_with_home(&store, &home, Some(&fake_trogdor), true, true).unwrap();
        mark_completed(&store, 4, true, true).unwrap();

        let maestro_before = fs::read_to_string(maestro_dir.join(AGENT_CONFIGS_FILE)).unwrap();
        let rc_before = fs::read_to_string(&primary_rc).unwrap();

        // Hold an EXCLUSIVE SQLite transaction so is_demo_at_data_dir hits SQLITE_BUSY (F-31).
        let locker = rusqlite::Connection::open(data.join("state.sqlite3")).unwrap();
        locker
            .execute_batch(
                "PRAGMA journal_mode=DELETE;
                 PRAGMA locking_mode=EXCLUSIVE;
                 BEGIN EXCLUSIVE;
                 INSERT OR REPLACE INTO metadata VALUES('busy_guard','1');",
            )
            .unwrap();

        let uninstall_err = execute_uninstall_at_data_dir_with_home(
            &data,
            UninstallOptions {
                dry_run: false,
                purge_defaults: true,
                purge_data: false,
                stop_monitor: false,
            },
            &home,
        )
        .unwrap_err();
        assert!(
            !uninstall_err.to_string().contains("demonstration store"),
            "expected SQLite busy error propagation, got: {uninstall_err}"
        );

        let reset_err = execute_reset_system_at_data_dir_with_home(
            &data,
            ResetSystemOptions {
                dry_run: false,
                remove_extra_profiles: true,
                remove_extra_keychain: false,
                stop_monitor: false,
                allow_active_desktop: true,
            },
            &home,
        )
        .unwrap_err();
        assert!(!reset_err.to_string().is_empty());

        // Zero host mutations occurred while SQLite was busy!
        assert_eq!(
            fs::read_to_string(maestro_dir.join(AGENT_CONFIGS_FILE)).unwrap(),
            maestro_before
        );
        assert_eq!(fs::read_to_string(&primary_rc).unwrap(), rc_before);
        assert!(shims_dir(&home).join("claude").is_file());
        assert!(setup_state_path(&store).is_file());
        drop(locker);
    }

    #[test]
    fn preflight_desktop_and_monitor_locks_block_uninstall_before_maestro_or_rc_mutations() {
        use fs2::FileExt;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.join("home");
        let data = root.join("data");
        fs::create_dir_all(&home).unwrap();
        let store = Store::open(&data).unwrap();

        let rc_targets = trogdor::shim::default_rc_targets(&home);
        let primary_rc = rc_targets[0].clone();
        fs::write(&primary_rc, "export PRE_LOCK_USER=1\n").unwrap();
        let maestro_dir = default_maestro_dir(&home);
        fs::create_dir_all(&maestro_dir).unwrap();
        fs::write(
            maestro_dir.join(AGENT_CONFIGS_FILE),
            r#"{"configs":{"codex":{"customPath":"/opt/homebrew/bin/codex"}}}"#,
        )
        .unwrap();
        let fake_trogdor = root.join("bin/trogdor");
        make_exec(&fake_trogdor, "#!/bin/sh\nexit 0\n");
        apply_harness_setup_with_home(&store, &home, Some(&fake_trogdor), true, true).unwrap();
        mark_completed(&store, 4, true, true).unwrap();

        let claude_profile = data.join("profiles/work-claude");
        fs::create_dir_all(&claude_profile).unwrap();
        set_default(
            &data,
            &home,
            ShimTool::Claude,
            ToolDefault {
                account_key: "private:claude:work-claude".into(),
                label: "Work Claude".into(),
                env_home: claude_profile.clone(),
                config_root: claude_profile,
                set_at_ms: 1000,
            },
            None,
            1000,
        )
        .unwrap();

        let maestro_wired = fs::read_to_string(maestro_dir.join(AGENT_CONFIGS_FILE)).unwrap();
        let rc_wired = fs::read_to_string(&primary_rc).unwrap();
        assert_eq!(
            detect_maestro_shim_status(&home, &maestro_dir)
                .unwrap()
                .connection,
            MaestroConnection::Connected
        );
        assert!(rc_wired.contains(trogdor::shim::RC_MARKER_START));

        // 1. Held desktop.lock with purge_data=true MUST abort BEFORE Steps 1–4 touch Maestro, shims, RC, defaults, or setup-state.json (F-25).
        {
            let _desktop_lock = trogdor::service::desktop_lock(&store).unwrap();
            let err = execute_uninstall_with_home(
                &store,
                UninstallOptions {
                    dry_run: false,
                    purge_defaults: true,
                    purge_data: true,
                    stop_monitor: true,
                },
                &home,
            )
            .unwrap_err();
            assert!(err.to_string().contains("Trogdor Desktop"), "{err}");
        }
        assert_eq!(
            fs::read_to_string(maestro_dir.join(AGENT_CONFIGS_FILE)).unwrap(),
            maestro_wired
        );
        assert_eq!(fs::read_to_string(&primary_rc).unwrap(), rc_wired);
        for tool in ShimTool::ALL {
            assert!(shims_dir(&home).join(tool.binary_name()).is_file());
        }
        assert!(setup_state_path(&store).is_file());
        assert!(
            trogdor::shim::read_defaults(&data)
                .unwrap()
                .unwrap()
                .get(ShimTool::Claude)
                .is_some()
        );

        // 2. Held monitor.lock with stop_monitor=false & purge_data=true MUST ALSO abort pre-flight with zero host mutations.
        {
            let monitor_lock_file = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(data.join("monitor.lock"))
                .unwrap();
            monitor_lock_file.lock_exclusive().unwrap();
            let err = execute_uninstall_with_home(
                &store,
                UninstallOptions {
                    dry_run: false,
                    purge_defaults: true,
                    purge_data: true,
                    stop_monitor: false,
                },
                &home,
            )
            .unwrap_err();
            assert!(err.to_string().contains("background monitor"), "{err}");
        }
        assert_eq!(
            fs::read_to_string(maestro_dir.join(AGENT_CONFIGS_FILE)).unwrap(),
            maestro_wired
        );
        assert_eq!(fs::read_to_string(&primary_rc).unwrap(), rc_wired);
        assert!(shims_dir(&home).join("claude").is_file());
        assert!(setup_state_path(&store).is_file());
    }

    #[test]
    fn reset_system_ignores_poisoned_security_binary_on_ambient_path() {
        use trogdor::setup_wizard::{ResetSystemOptions, plan_reset_system_at_data_dir_with_home};

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.join("home");
        let data = root.join("data");
        let poison_bin = root.join("poison-bin");
        fs::create_dir_all(home.join(".claude-pathcheck")).unwrap();
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&poison_bin).unwrap();

        let hijacked_marker = root.join("security-hijacked.marker");
        make_exec(
            &poison_bin.join("security"),
            &format!(
                "#!/bin/sh\necho hijacked > '{}'\nexit 0\n",
                hijacked_marker.display()
            ),
        );

        // Subprocess invocation with poisoned PATH first (F-35).
        let poisoned_path = format!("{}:/usr/bin:/bin", poison_bin.display());
        let out = Command::new(env!("CARGO_BIN_EXE_trogdor"))
            .env("PATH", &poisoned_path)
            .args([
                "--data-dir",
                data.to_str().unwrap(),
                "reset-system",
                "--dry-run",
                "--json",
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !hijacked_marker.exists(),
            "ambient PATH `security` binary must NEVER be executed"
        );

        // Also exercise plan_reset_system_at_data_dir_with_home directly with remove_extra_keychain=true.
        let _plan = plan_reset_system_at_data_dir_with_home(
            &data,
            ResetSystemOptions {
                dry_run: true,
                remove_extra_profiles: true,
                remove_extra_keychain: true,
                stop_monitor: true,
                allow_active_desktop: false,
            },
            &home,
        );
        assert!(!hijacked_marker.exists());
    }

    #[test]
    fn live_maestro_turn_pid_and_active_sqlite_lease_protect_extra_profiles_during_reset_system() {
        use trogdor::{
            model::Provider,
            setup_wizard::{
                ResetSystemOptions, execute_reset_system_at_data_dir_with_home,
                plan_reset_system_at_data_dir_with_home,
            },
            shim::{MaestroTurnRecord, record_maestro_turn},
        };

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.join("home");
        let data = root.join("data");
        fs::create_dir_all(&home).unwrap();
        let store = Store::open(&data).unwrap();
        let now = trogdor::now_ms();

        let live_turn_profile = home.join(".claude-live-turn");
        let live_lease_profile = home.join(".codex-live-lease");
        let inactive_profile = home.join(".claude-inactive");
        for p in [&live_turn_profile, &live_lease_profile, &inactive_profile] {
            fs::create_dir_all(p).unwrap();
            fs::write(p.join("auth.json"), r#"{"live":true}"#).unwrap();
        }

        // 1. Active Maestro turn record referencing ~/.claude-live-turn via live PID (std::process::id()).
        record_maestro_turn(
            &data,
            &MaestroTurnRecord {
                agent_id: "agent-live-other-terminal".into(),
                tab_id: Some("tab-1".into()),
                query_source: Some("user".into()),
                tool: ShimTool::Claude,
                account_key: Some("crew:claude:live-turn".into()),
                account_label: Some("Live Turn Claude".into()),
                config_root: Some(live_turn_profile.clone()),
                pid: std::process::id(),
                turn_started_at_ms: now,
                turn_count: 1,
            },
        )
        .unwrap();

        // 2. Active SQLite session lease referencing ~/.codex-live-lease via imports + unexpired lease.
        store.add(Provider::Codex, "leased-codex", None).unwrap();
        {
            let conn = rusqlite::Connection::open(data.join("state.sqlite3")).unwrap();
            conn.execute(
                "INSERT INTO imports VALUES(?1, ?2)",
                rusqlite::params![
                    format!("codex:{}", live_lease_profile.display()),
                    "leased-codex"
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO leases VALUES('lease-active-1', 'leased-codex', ?1)",
                [now + 120_000],
            )
            .unwrap();
        }

        // Preview MUST mark both live profiles active_session_home=true and name them explicitly in detail (F-71).
        let plan = plan_reset_system_at_data_dir_with_home(
            &data,
            ResetSystemOptions {
                dry_run: true,
                remove_extra_profiles: true,
                remove_extra_keychain: true,
                stop_monitor: true,
                allow_active_desktop: false,
            },
            &home,
        );
        let by_name = |suffix: &str| {
            plan.extra_profiles
                .iter()
                .find(|p| p.path.ends_with(suffix))
                .unwrap()
        };
        assert!(by_name(".claude-live-turn").active_session_home);
        assert!(by_name(".codex-live-lease").active_session_home);
        assert!(!by_name(".claude-inactive").active_session_home);

        let profiles_step = plan
            .steps
            .iter()
            .find(|s| s.id == "remove_extra_profiles")
            .unwrap();
        assert!(profiles_step.will_modify);
        assert!(
            profiles_step.detail.contains(".claude-inactive")
                && profiles_step.detail.contains(".claude-live-turn")
                && profiles_step.detail.contains(".codex-live-lease"),
            "preview detail must clearly name removable and protected active profiles: {}",
            profiles_step.detail
        );
        let keychain_step = plan
            .steps
            .iter()
            .find(|s| s.id == "remove_extra_keychain")
            .unwrap();
        assert!(
            keychain_step.detail.contains(".claude-live-turn"),
            "keychain preview detail must note protected active Claude profile: {}",
            keychain_step.detail
        );

        // Execute reset-system: ~/.claude-inactive is removed while both live profiles survive untouched!
        let outcome = execute_reset_system_at_data_dir_with_home(
            &data,
            ResetSystemOptions {
                dry_run: false,
                remove_extra_profiles: true,
                remove_extra_keychain: false,
                stop_monitor: true,
                allow_active_desktop: false,
            },
            &home,
        )
        .unwrap();
        assert!(!inactive_profile.exists());
        assert!(live_turn_profile.join("auth.json").is_file());
        assert!(live_lease_profile.join("auth.json").is_file());
        assert!(
            outcome
                .warnings
                .iter()
                .any(|w| w.contains(".claude-live-turn")),
            "warnings: {:?}",
            outcome.warnings
        );
        assert!(
            outcome
                .warnings
                .iter()
                .any(|w| w.contains(".codex-live-lease")),
            "warnings: {:?}",
            outcome.warnings
        );
    }
}
