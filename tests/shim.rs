use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};
use trogdor::shim::{
    DrainState, DrainStep, PendingDrain, ProviderActivity, SCHEMA_VERSION, SHIM_MAGIC_HEADER,
    ShimTool, ToolDefault, build_shim_command_with_env, clear_default, defaults_path,
    inspect_status, install_shims, read_defaults, repair_shim_path, set_default,
    shell_reload_snippet, shims_dir, validate_tool_default,
};

#[cfg(unix)]
use trogdor::shim::{
    ActiveDefaults, MasterShimState, PathResolutionState, RC_MARKER_END, RC_MARKER_START,
    default_rc_targets, inspect_status_live, inspect_status_live_with_path, move_rc_block_to_end,
    resolve_real_binary, uninstall_shims,
};

fn make_exec(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn atomic_store_cas_schema_and_symlink_guards_hold() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let data = root.join("data");
    let claude_work = home.join(".claude-work");
    fs::create_dir_all(&claude_work).unwrap();
    fs::create_dir_all(&data).unwrap();

    assert_eq!(read_defaults(&data).unwrap(), None);

    let entry = ToolDefault {
        account_key: "crew:claude:work".into(),
        label: "Claude · work".into(),
        env_home: claude_work.clone(),
        config_root: claude_work.clone(),
        set_at_ms: 1_000,
    };
    let saved = set_default(&data, &home, ShimTool::Claude, entry.clone(), None, 1_000).unwrap();
    assert_eq!(saved.version, SCHEMA_VERSION);
    assert_eq!(saved.updated_at_ms, 1_000);
    assert_eq!(
        saved.get(ShimTool::Claude).unwrap().account_key,
        "crew:claude:work"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(defaults_path(&data))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "active-defaults.json must be 0600");
    }

    // Per-tool CAS mismatch fails without mutating file.
    assert!(
        set_default(
            &data,
            &home,
            ShimTool::Claude,
            entry.clone(),
            Some(Some(999)),
            2_000
        )
        .is_err()
    );
    assert_eq!(read_defaults(&data).unwrap().unwrap().updated_at_ms, 1_000);

    // Flipping an unrelated tool (Codex) must NOT break Claude's per-tool CAS.
    let codex_work = home.join(".codex-work");
    fs::create_dir_all(&codex_work).unwrap();
    let codex_entry = ToolDefault {
        account_key: "crew:codex:work".into(),
        label: "Codex · work".into(),
        env_home: codex_work.clone(),
        config_root: codex_work,
        set_at_ms: 1_500,
    };
    let _ = set_default(
        &data,
        &home,
        ShimTool::Codex,
        codex_entry,
        Some(None),
        1_500,
    )
    .unwrap();

    // Matching Claude per-tool CAS still succeeds even though global updated_at_ms advanced!
    let updated = set_default(
        &data,
        &home,
        ShimTool::Claude,
        entry,
        Some(Some(1_000)),
        2_000,
    )
    .unwrap();
    assert_eq!(updated.updated_at_ms, 2_000);

    // Clear removes tool cleanly.
    let cleared = clear_default(&data, Some(ShimTool::Claude), 3_000).unwrap();
    assert!(cleared.get(ShimTool::Claude).is_none());
    let cleared_all = clear_default(&data, None, 3_500).unwrap();
    assert!(cleared_all.tools.is_empty());

    // Wrong version / unknown fields / >16 KiB / ANSI control chars in label fail closed.
    fs::write(
        defaults_path(&data),
        r#"{"version":99,"updated_at_ms":1,"tools":{}}"#,
    )
    .unwrap();
    assert!(read_defaults(&data).is_err());

    fs::write(
        defaults_path(&data),
        r#"{"version":1,"updated_at_ms":1,"tools":{},"evil":true}"#,
    )
    .unwrap();
    assert!(read_defaults(&data).is_err());

    fs::write(
        defaults_path(&data),
        format!(
            r#"{{"version":1,"updated_at_ms":1,"tools":{{"claude":{{"account_key":"crew:claude:work","label":"\u001b[31mEvil","env_home":"{}","config_root":"{}","set_at_ms":1}}}}}}"#,
            claude_work.display(),
            claude_work.display()
        ),
    )
    .unwrap();
    assert!(read_defaults(&data).is_err());

    // Corrupt file is surfaced in inspect_status().defaults_error AND recoverable via clear_default!
    fs::write(defaults_path(&data), "x".repeat(20_000)).unwrap();
    assert!(read_defaults(&data).is_err());
    let corrupt_status = inspect_status(&data, &home, None);
    assert!(corrupt_status.defaults_error.is_some());
    let recovered = clear_default(&data, None, 4_000).unwrap();
    assert!(recovered.tools.is_empty());
    assert!(read_defaults(&data).unwrap().is_some());

    // Symlinked active-defaults.json is rejected by both read_defaults and clear_default.
    #[cfg(unix)]
    {
        let decoy = root.join("decoy.json");
        fs::write(&decoy, r#"{"version":1,"updated_at_ms":1,"tools":{}}"#).unwrap();
        fs::remove_file(defaults_path(&data)).unwrap();
        std::os::unix::fs::symlink(&decoy, defaults_path(&data)).unwrap();
        assert!(read_defaults(&data).is_err());
        assert!(clear_default(&data, None, 5_000).is_err());
    }
}

#[test]
fn containment_and_structural_pairing_reject_arbitrary_and_cross_tool_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let data = root.join("data");
    let claude_native = home.join(".claude");
    let claude_extra = home.join(".claude-fyc");
    let agy_native_cfg = home.join(".gemini/antigravity-cli");
    let agy_crew_home = home.join(".crew-homes/antigravity-drestablet");
    let agy_crew_cfg = agy_crew_home.join(".gemini/antigravity-cli");
    let priv_codex = data.join("profiles/work-1");
    let outside = home.join("Desktop");

    for d in [
        &claude_native,
        &claude_extra,
        &agy_native_cfg,
        &agy_crew_cfg,
        &priv_codex,
        &outside,
    ] {
        fs::create_dir_all(d).unwrap();
    }

    let mk = |env_home: &Path, config_root: &Path| ToolDefault {
        account_key: "acct".into(),
        label: "Acct".into(),
        env_home: env_home.to_path_buf(),
        config_root: config_root.to_path_buf(),
        set_at_ms: 1,
    };

    // Valid paths pass
    assert!(
        validate_tool_default(
            &data,
            &home,
            ShimTool::Claude,
            &mk(&claude_native, &claude_native)
        )
        .is_ok()
    );
    assert!(
        validate_tool_default(
            &data,
            &home,
            ShimTool::Claude,
            &mk(&claude_extra, &claude_extra)
        )
        .is_ok()
    );
    assert!(
        validate_tool_default(&data, &home, ShimTool::Codex, &mk(&priv_codex, &priv_codex)).is_ok()
    );
    assert!(
        validate_tool_default(
            &data,
            &home,
            ShimTool::Antigravity,
            &mk(&home, &agy_native_cfg)
        )
        .is_ok()
    );
    assert!(
        validate_tool_default(
            &data,
            &home,
            ShimTool::Antigravity,
            &mk(&agy_crew_home, &agy_crew_cfg)
        )
        .is_ok()
    );

    // Invalid / cross-tool / outside paths rejected
    assert!(
        validate_tool_default(&data, &home, ShimTool::Claude, &mk(&outside, &outside)).is_err()
    );
    assert!(
        validate_tool_default(
            &data,
            &home,
            ShimTool::Claude,
            &mk(Path::new("/"), Path::new("/"))
        )
        .is_err()
    );
    assert!(
        validate_tool_default(
            &data,
            &home,
            ShimTool::Antigravity,
            &mk(&agy_crew_home, &claude_extra)
        )
        .is_err()
    );
    assert!(
        validate_tool_default(
            &data,
            &home,
            ShimTool::Claude,
            &mk(&claude_native, &claude_extra)
        )
        .is_err()
    );

    #[cfg(unix)]
    {
        let link_profile = home.join(".claude-evil");
        std::os::unix::fs::symlink(&claude_extra, &link_profile).unwrap();
        assert!(
            validate_tool_default(
                &data,
                &home,
                ShimTool::Claude,
                &mk(&link_profile, &link_profile)
            )
            .is_err()
        );
    }
}

#[test]
fn recursion_prevention_skips_shims_symlinks_and_copied_wrappers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let shims = shims_dir(&home);
    let decoy_dir = root.join("decoy-bin");
    let real_dir = root.join("real-bin");
    fs::create_dir_all(&shims).unwrap();
    fs::create_dir_all(&decoy_dir).unwrap();
    fs::create_dir_all(&real_dir).unwrap();

    // 1) Normal shim inside ~/.trogdor/shims
    make_exec(
        &shims.join("claude"),
        &format!("#!/bin/sh\n{SHIM_MAGIC_HEADER} claude\nexec /bin/false\n"),
    );
    // 2) Copied shim wrapper placed earlier in another dir
    make_exec(
        &decoy_dir.join("claude"),
        &format!("#!/bin/sh\n{SHIM_MAGIC_HEADER} claude\nexec /bin/false\n"),
    );
    // 3) Symlink pointing into ~/.trogdor/shims
    #[cfg(unix)]
    {
        let sym_dir = root.join("sym-bin");
        fs::create_dir_all(&sym_dir).unwrap();
        std::os::unix::fs::symlink(shims.join("claude"), sym_dir.join("claude")).unwrap();
        // 4) Real binary
        let real = real_dir.join("claude");
        make_exec(&real, "#!/bin/sh\necho real\n");

        let joined = std::env::join_paths([&shims, &sym_dir, &decoy_dir, &real_dir]).unwrap();
        let resolved = resolve_real_binary(ShimTool::Claude, &home, Some(joined.as_os_str()))
            .expect("should skip all shims and find real binary");
        assert_eq!(resolved, real);
    }
}

#[test]
fn env_isolation_keychain_rule_bypass_and_corrupt_passthrough_work() {
    let dir = tempfile::tempdir().unwrap();
    let _kc_guard = trogdor::profiles::IsolatedKeychainGuard::new(dir.path());
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let data = root.join("data");
    let agy_native_cfg = home.join(".gemini/antigravity-cli");
    let agy_iso_home = home.join(".crew-homes/antigravity-drestablet");
    let agy_iso_cfg = agy_iso_home.join(".gemini/antigravity-cli");
    fs::create_dir_all(&agy_native_cfg).unwrap();
    fs::create_dir_all(&agy_iso_cfg).unwrap();
    fs::create_dir_all(&data).unwrap();
    fs::write(home.join(".gitconfig"), "[user]\nname=Test\n").unwrap();

    let fake_bin = Path::new("/usr/bin/env");
    let args = vec![OsString::from("--version")];

    // Isolated Antigravity sets HOME, USERPROFILE, AGY_CONFIG_DIR, AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1, GIT_CONFIG_GLOBAL.
    set_default(
        &data,
        &home,
        ShimTool::Antigravity,
        ToolDefault {
            account_key: "crew:antigravity:drestablet".into(),
            label: "DresTablet".into(),
            env_home: agy_iso_home.clone(),
            config_root: agy_iso_cfg.clone(),
            set_at_ms: 100,
        },
        None,
        100,
    )
    .unwrap();

    // Even when a parent agy/Maestro subshell exports ANTIGRAVITY_APP_DATA_DIR pointing at the
    // native profile, the shim must override it to the selected target profile instead of leaking
    // native app data or treating it as a caller override.
    let (cmd, warn) = build_shim_command_with_env(
        ShimTool::Antigravity,
        &data,
        &home,
        fake_bin,
        &args,
        0,
        |k| match k {
            "HOME" => Some(home.as_os_str().to_os_string()),
            "ANTIGRAVITY_APP_DATA_DIR" => Some(agy_native_cfg.as_os_str().to_os_string()),
            _ => None,
        },
    );
    assert!(warn.is_none());
    let envs: Vec<(String, Option<String>)> = cmd
        .get_envs()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.map(|x| x.to_string_lossy().into_owned()),
            )
        })
        .collect();
    assert!(
        envs.iter()
            .any(|(k, v)| k == "HOME" && v.as_deref() == Some(agy_iso_home.to_str().unwrap()))
    );
    assert!(envs.iter().any(|(k, v)| k == "ANTIGRAVITY_APP_DATA_DIR"
        && v.as_deref() == Some(agy_iso_cfg.to_str().unwrap())));
    assert!(
        envs.iter()
            .any(|(k, v)| k == "AGY_CLI_FORCE_FILE_TOKEN_STORAGE" && v.as_deref() == Some("1"))
    );
    assert!(
        envs.iter()
            .any(|(k, v)| k == "GIT_CONFIG_GLOBAL" && v.is_some())
    );
    #[cfg(target_os = "macos")]
    {
        let iso_kc = agy_iso_home.join("Library/Keychains/login.keychain-db");
        let kc_meta = fs::symlink_metadata(&iso_kc)
            .expect("isolated Antigravity shim must bootstrap macOS keychain");
        assert!(!trogdor::profiles::is_link(&kc_meta) && kc_meta.is_file() && kc_meta.len() > 0);
        assert!(
            !home.join("Library/Keychains").exists(),
            "native home Library/Keychains must never be created or touched"
        );
    }
    assert!(shell_reload_snippet().starts_with("source ~/"));

    // Bypass env skips injection completely.
    let (bypass_cmd, bypass_warn) = build_shim_command_with_env(
        ShimTool::Antigravity,
        &data,
        &home,
        fake_bin,
        &args,
        0,
        |k| match k {
            "TROGDOR_BYPASS_SHIM" => Some(OsString::from("1")),
            "HOME" => Some(home.as_os_str().to_os_string()),
            _ => None,
        },
    );
    assert!(bypass_warn.is_none());
    assert!(
        !bypass_cmd
            .get_envs()
            .any(|(k, _)| k == std::ffi::OsStr::new("TROGDOR_SHIM_ACCOUNT"))
    );

    // Caller explicit AGY_CONFIG_DIR override skips injection.
    let (override_cmd, _) = build_shim_command_with_env(
        ShimTool::Antigravity,
        &data,
        &home,
        fake_bin,
        &args,
        0,
        |k| match k {
            "AGY_CONFIG_DIR" => Some(OsString::from("/custom/agy")),
            "HOME" => Some(home.as_os_str().to_os_string()),
            _ => None,
        },
    );
    assert!(
        !override_cmd
            .get_envs()
            .any(|(k, _)| k == std::ffi::OsStr::new("TROGDOR_SHIM_ACCOUNT"))
    );

    // Native Keychain Antigravity removes AGY_CLI_FORCE_FILE_TOKEN_STORAGE.
    set_default(
        &data,
        &home,
        ShimTool::Antigravity,
        ToolDefault {
            account_key: "crew:antigravity:local".into(),
            label: "Local".into(),
            env_home: home.clone(),
            config_root: agy_native_cfg.clone(),
            set_at_ms: 200,
        },
        None,
        200,
    )
    .unwrap();
    let (native_cmd, native_warn) = build_shim_command_with_env(
        ShimTool::Antigravity,
        &data,
        &home,
        fake_bin,
        &args,
        0,
        |k| match k {
            "HOME" => Some(home.as_os_str().to_os_string()),
            "ANTIGRAVITY_APP_DATA_DIR" => Some(agy_iso_cfg.as_os_str().to_os_string()),
            _ => None,
        },
    );
    assert!(native_warn.is_none());
    assert!(native_cmd.get_envs().any(|(k, v)| {
        k == std::ffi::OsStr::new("AGY_CLI_FORCE_FILE_TOKEN_STORAGE") && v.is_none()
    }));
    assert!(native_cmd.get_envs().any(|(k, v)| {
        k == std::ffi::OsStr::new("ANTIGRAVITY_APP_DATA_DIR")
            && v == Some(agy_native_cfg.as_os_str())
    }));

    // profiles::configure pins ANTIGRAVITY_APP_DATA_DIR for Antigravity accounts.
    let agy_profile_dir = data.join("profiles/agy-prof");
    fs::create_dir_all(agy_profile_dir.join(".gemini/antigravity-cli")).unwrap();
    let agy_acct = trogdor::model::Account {
        id: "agy-prof".into(),
        provider: trogdor::model::Provider::Antigravity,
        enabled: true,
        daily_token_limit: None,
        authenticated: true,
    };
    let mut prof_cmd = std::process::Command::new("/usr/bin/env");
    trogdor::profiles::configure(&mut prof_cmd, &data, &agy_acct).unwrap();
    let expected_prof_app_data = agy_profile_dir
        .canonicalize()
        .unwrap()
        .join(".gemini/antigravity-cli");
    assert!(prof_cmd.get_envs().any(|(k, v)| {
        k == std::ffi::OsStr::new("ANTIGRAVITY_APP_DATA_DIR")
            && v == Some(expected_prof_app_data.as_os_str())
    }));
    #[cfg(target_os = "macos")]
    {
        let prof_kc = agy_profile_dir.join("Library/Keychains/login.keychain-db");
        let prof_kc_meta = fs::symlink_metadata(&prof_kc)
            .expect("profiles::configure must bootstrap macOS keychain for Antigravity");
        assert!(
            !trogdor::profiles::is_link(&prof_kc_meta)
                && prof_kc_meta.is_file()
                && prof_kc_meta.len() > 0
        );
    }

    // Tampered symlink at `<iso_home>/Library/Keychains` fails closed with a warning and never injects HOME.
    #[cfg(target_os = "macos")]
    {
        let tampered_home = home.join(".crew-homes/antigravity-tampered");
        let tampered_cfg = tampered_home.join(".gemini/antigravity-cli");
        fs::create_dir_all(&tampered_cfg).unwrap();
        fs::create_dir_all(tampered_home.join("Library")).unwrap();
        let decoy = root.join("decoy-keychains");
        fs::create_dir_all(&decoy).unwrap();
        std::os::unix::fs::symlink(&decoy, tampered_home.join("Library/Keychains")).unwrap();
        set_default(
            &data,
            &home,
            ShimTool::Antigravity,
            ToolDefault {
                account_key: "crew:antigravity:tampered".into(),
                label: "Tampered".into(),
                env_home: tampered_home.clone(),
                config_root: tampered_cfg.clone(),
                set_at_ms: 205,
            },
            None,
            205,
        )
        .unwrap();
        let (tampered_cmd, tampered_warn) = build_shim_command_with_env(
            ShimTool::Antigravity,
            &data,
            &home,
            fake_bin,
            &args,
            0,
            |k| (k == "HOME").then(|| home.as_os_str().to_os_string()),
        );
        assert!(
            tampered_warn
                .as_deref()
                .is_some_and(|w| w.contains("could not initialize isolated profile")),
            "expected symlink-tampered profile warning, got: {tampered_warn:?}"
        );
        assert!(
            !tampered_cmd
                .get_envs()
                .any(|(k, _)| k == std::ffi::OsStr::new("TROGDOR_SHIM_ACCOUNT")),
            "tampered isolated keychain must fail closed and not pin account"
        );
    }

    // Native ~/.claude MUST remove CLAUDE_CONFIG_DIR (preserves macOS Keychain default namespace),
    // while non-native ~/.claude-work sets CLAUDE_CONFIG_DIR.
    let claude_native = home.join(".claude");
    let claude_work = home.join(".claude-work");
    fs::create_dir_all(&claude_native).unwrap();
    fs::create_dir_all(&claude_work).unwrap();
    set_default(
        &data,
        &home,
        ShimTool::Claude,
        ToolDefault {
            account_key: "crew:claude:local".into(),
            label: "Claude Local".into(),
            env_home: claude_native.clone(),
            config_root: claude_native.clone(),
            set_at_ms: 210,
        },
        None,
        210,
    )
    .unwrap();
    let (claude_native_cmd, _) =
        build_shim_command_with_env(ShimTool::Claude, &data, &home, fake_bin, &args, 0, |k| {
            (k == "HOME").then(|| home.as_os_str().to_os_string())
        });
    assert!(
        claude_native_cmd
            .get_envs()
            .any(|(k, v)| k == std::ffi::OsStr::new("CLAUDE_CONFIG_DIR") && v.is_none()),
        "native ~/.claude must remove CLAUDE_CONFIG_DIR to preserve macOS Keychain namespace"
    );

    set_default(
        &data,
        &home,
        ShimTool::Claude,
        ToolDefault {
            account_key: "crew:claude:work".into(),
            label: "Claude Work".into(),
            env_home: claude_work.clone(),
            config_root: claude_work.clone(),
            set_at_ms: 220,
        },
        None,
        220,
    )
    .unwrap();
    let (claude_work_cmd, _) =
        build_shim_command_with_env(ShimTool::Claude, &data, &home, fake_bin, &args, 0, |k| {
            (k == "HOME").then(|| home.as_os_str().to_os_string())
        });
    assert!(claude_work_cmd.get_envs().any(|(k, v)| {
        k == std::ffi::OsStr::new("CLAUDE_CONFIG_DIR")
            && v.and_then(|x| x.to_str()) == claude_work.to_str()
    }));

    // Corrupt active-defaults.json returns warning + safe pass-through.
    fs::write(defaults_path(&data), "{not valid json").unwrap();
    let (corrupt_cmd, corrupt_warn) = build_shim_command_with_env(
        ShimTool::Antigravity,
        &data,
        &home,
        fake_bin,
        &args,
        0,
        |k| (k == "HOME").then(|| home.as_os_str().to_os_string()),
    );
    assert!(corrupt_warn.unwrap().contains("active-defaults.json"));
    assert!(
        !corrupt_cmd
            .get_envs()
            .any(|(k, _)| k == std::ffi::OsStr::new("TROGDOR_SHIM_ACCOUNT"))
    );
}

#[test]
fn drain_state_machine_enforces_hysteresis_nan_safety_and_cancellation() {
    let target = ToolDefault {
        account_key: "crew:antigravity:drestablet".into(),
        label: "DresTablet".into(),
        env_home: PathBuf::from("/tmp/a"),
        config_root: PathBuf::from("/tmp/a/.gemini/antigravity-cli"),
        set_at_ms: 1_000,
    };
    let mut drain = PendingDrain::new(ShimTool::Antigravity, target, Some(100), 1_000, 1, true);

    // Busy session holds
    assert_eq!(
        drain.evaluate(
            ProviderActivity {
                observed_at_ms: 2_000,
                snapshot_fresh: true,
                active_sessions: 1,
                burn_velocity: 0.0,
                target_still_present_and_enabled: true,
            },
            2_000,
        ),
        DrainStep::Pending
    );

    // NaN velocity fails closed as busy
    assert_eq!(
        drain.evaluate(
            ProviderActivity {
                observed_at_ms: 3_000,
                snapshot_fresh: true,
                active_sessions: 0,
                burn_velocity: f64::NAN,
                target_still_present_and_enabled: true,
            },
            3_000,
        ),
        DrainStep::Pending
    );
    assert!(matches!(
        drain.state,
        DrainState::WaitingForWork { burning: true, .. }
    ));

    // Tick 1 idle starts cooldown
    assert_eq!(
        drain.evaluate(
            ProviderActivity {
                observed_at_ms: 4_000,
                snapshot_fresh: true,
                active_sessions: 0,
                burn_velocity: 0.0,
                target_still_present_and_enabled: true,
            },
            4_000,
        ),
        DrainStep::Pending
    );

    // Stale snapshot or duplicate observed_at_ms must not advance cooldown
    assert_eq!(
        drain.evaluate(
            ProviderActivity {
                observed_at_ms: 4_000,
                snapshot_fresh: true,
                active_sessions: 0,
                burn_velocity: 0.0,
                target_still_present_and_enabled: true,
            },
            20_000,
        ),
        DrainStep::Pending
    );
    assert_eq!(
        drain.evaluate(
            ProviderActivity {
                observed_at_ms: 5_000,
                snapshot_fresh: false,
                active_sessions: 0,
                burn_velocity: 0.0,
                target_still_present_and_enabled: true,
            },
            20_000,
        ),
        DrainStep::Pending
    );

    // Tick 2 idle under 10s still holds
    assert_eq!(
        drain.evaluate(
            ProviderActivity {
                observed_at_ms: 9_000,
                snapshot_fresh: true,
                active_sessions: 0,
                burn_velocity: 0.0,
                target_still_present_and_enabled: true,
            },
            9_000,
        ),
        DrainStep::Pending
    );

    // Activity spike resets cooldown
    assert_eq!(
        drain.evaluate(
            ProviderActivity {
                observed_at_ms: 10_000,
                snapshot_fresh: true,
                active_sessions: 0,
                burn_velocity: 120.0,
                target_still_present_and_enabled: true,
            },
            10_000,
        ),
        DrainStep::Pending
    );
    assert!(matches!(drain.state, DrainState::WaitingForWork { .. }));

    // Fresh 2-tick >=10s idle sequence flips!
    assert_eq!(
        drain.evaluate(
            ProviderActivity {
                observed_at_ms: 11_000,
                snapshot_fresh: true,
                active_sessions: 0,
                burn_velocity: 0.0,
                target_still_present_and_enabled: true,
            },
            11_000,
        ),
        DrainStep::Pending
    );
    assert_eq!(
        drain.evaluate(
            ProviderActivity {
                observed_at_ms: 21_500,
                snapshot_fresh: true,
                active_sessions: 0,
                burn_velocity: 0.0,
                target_still_present_and_enabled: true,
            },
            21_500,
        ),
        DrainStep::ReadyToFlip
    );

    // Removed target cancels immediately
    assert!(matches!(
        drain.evaluate(
            ProviderActivity {
                observed_at_ms: 22_000,
                snapshot_fresh: true,
                active_sessions: 0,
                burn_velocity: 0.0,
                target_still_present_and_enabled: false,
            },
            22_000,
        ),
        DrainStep::Cancel { .. }
    ));
}

#[cfg(unix)]
#[test]
fn shim_install_uninstall_and_rc_blocks_are_idempotent_and_safe() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let data = root.join("data");
    let fake_trogdor = root.join("trogdor");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&data).unwrap();
    make_exec(&fake_trogdor, "#!/bin/sh\nexit 0\n");

    let zshrc = default_rc_targets(&home).remove(0);
    let original_rc = "# user config\nexport FOO=bar\n";
    fs::write(&zshrc, original_rc).unwrap();

    // Install twice (idempotent)
    let r1 = install_shims(&home, &fake_trogdor, None, std::slice::from_ref(&zshrc)).unwrap();
    assert_eq!(r1.shims_written.len(), 5);
    assert_eq!(r1.rc_updated.len(), 1);
    let after_first = fs::read_to_string(&zshrc).unwrap();
    assert!(after_first.contains(RC_MARKER_START));
    assert!(after_first.contains(RC_MARKER_END));

    let r2 = install_shims(&home, &fake_trogdor, None, std::slice::from_ref(&zshrc)).unwrap();
    assert!(r2.rc_updated.is_empty());
    assert_eq!(fs::read_to_string(&zshrc).unwrap(), after_first);

    // Inspect status with shims first on PATH vs shadowed
    let real_bin = root.join("real");
    fs::create_dir_all(&real_bin).unwrap();
    for t in ShimTool::ALL {
        make_exec(&real_bin.join(t.binary_name()), "#!/bin/sh\nexit 0\n");
    }
    let path_good = std::env::join_paths([shims_dir(&home), real_bin.clone()]).unwrap();
    let st_good = inspect_status(&data, &home, Some(path_good.as_os_str()));
    assert_eq!(st_good.master, MasterShimState::Active);
    assert!(
        st_good
            .tools
            .iter()
            .all(|t| t.path_state == PathResolutionState::Shimmed)
    );

    let path_shadowed = std::env::join_paths([real_bin.clone(), shims_dir(&home)]).unwrap();
    let st_bad = inspect_status(&data, &home, Some(path_shadowed.as_os_str()));
    assert_eq!(st_bad.master, MasterShimState::ShellConfigured);
    assert!(
        st_bad
            .tools
            .iter()
            .all(|t| matches!(t.path_state, PathResolutionState::Shadowed(_)))
    );

    // Drop an unrelated user file in ~/.trogdor/shims; uninstall must preserve it.
    let unrelated = shims_dir(&home).join("my-custom-tool");
    fs::write(&unrelated, "#!/bin/sh\necho keep\n").unwrap();

    let un = uninstall_shims(&home, std::slice::from_ref(&zshrc)).unwrap();
    assert_eq!(un.shims_removed.len(), 5);
    assert!(unrelated.exists());
    assert_eq!(fs::read_to_string(&zshrc).unwrap(), original_rc);

    // Unbalanced, duplicate, and mid-line markers handled safely
    fs::write(&zshrc, format!("{original_rc}\n{RC_MARKER_START}\n")).unwrap();
    assert!(install_shims(&home, &fake_trogdor, None, std::slice::from_ref(&zshrc)).is_err());

    fs::write(
        &zshrc,
        format!("{original_rc}\n{RC_MARKER_START}\n{RC_MARKER_START}\n{RC_MARKER_END}\n"),
    )
    .unwrap();
    assert!(install_shims(&home, &fake_trogdor, None, std::slice::from_ref(&zshrc)).is_err());

    let midline =
        format!("echo \"start {RC_MARKER_START}\"\nexport KEEP=1\necho \"end {RC_MARKER_END}\"\n");
    fs::write(&zshrc, &midline).unwrap();
    let _ = install_shims(&home, &fake_trogdor, None, std::slice::from_ref(&zshrc)).unwrap();
    let after_mid = fs::read_to_string(&zshrc).unwrap();
    assert!(after_mid.starts_with(&midline));
    let _ = uninstall_shims(&home, std::slice::from_ref(&zshrc)).unwrap();
    assert_eq!(fs::read_to_string(&zshrc).unwrap(), midline);

    // Symlinked rc is skipped safely without replacing link
    #[cfg(unix)]
    {
        let dot_target = root.join("dotfiles-zshrc");
        fs::write(&dot_target, original_rc).unwrap();
        let sym_rc = home.join(".zprofile");
        std::os::unix::fs::symlink(&dot_target, &sym_rc).unwrap();
        let r_sym =
            install_shims(&home, &fake_trogdor, None, std::slice::from_ref(&sym_rc)).unwrap();
        assert_eq!(r_sym.rc_skipped_symlinks, vec![sym_rc.clone()]);
        assert_eq!(fs::read_to_string(&dot_target).unwrap(), original_rc);
    }

    // ActiveDefaults::empty helper check
    assert!(ActiveDefaults::empty(0).tools.is_empty());
}

#[cfg(unix)]
#[test]
fn repair_shim_path_moves_block_to_end_enforces_front_precedence_and_skips_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let fake_trogdor = root.join("trogdor");
    fs::create_dir_all(&home).unwrap();
    make_exec(&fake_trogdor, "#!/bin/sh\nexit 0\n");

    let zshrc = home.join(".zshrc");
    let shadowed_rc = format!(
        "# old install before homebrew\n{RC_MARKER_START}\nexport PATH=\"$HOME/.trogdor/shims:$PATH\"\n{RC_MARKER_END}\n\nexport PATH=\"/opt/homebrew/bin:$PATH\"\n"
    );
    fs::write(&zshrc, &shadowed_rc).unwrap();

    // Symlinked .zprofile must be skipped cleanly.
    let dot_target = root.join("dotfiles-zprofile");
    fs::write(&dot_target, "# dotfiles\n").unwrap();
    let sym_zprofile = home.join(".zprofile");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&dot_target, &sym_zprofile).unwrap();

    let targets = vec![zshrc.clone(), sym_zprofile.clone()];
    let report = repair_shim_path(&home, &fake_trogdor, None, &targets).unwrap();
    assert_eq!(report.shims_written.len(), 5);
    assert_eq!(report.rc_updated, vec![zshrc.clone()]);
    #[cfg(unix)]
    {
        assert_eq!(report.rc_skipped_symlinks, vec![sym_zprofile]);
        assert_eq!(fs::read_to_string(&dot_target).unwrap(), "# dotfiles\n");
    }

    let repaired = fs::read_to_string(&zshrc).unwrap();
    let brew_pos = repaired.find("/opt/homebrew/bin").unwrap();
    let marker_pos = repaired.find(RC_MARKER_START).unwrap();
    assert!(
        marker_pos > brew_pos,
        "repair_shim_path must move Trogdor block after later PATH exports"
    );

    // Second repair is a no-op on RC content.
    let report2 =
        repair_shim_path(&home, &fake_trogdor, None, std::slice::from_ref(&zshrc)).unwrap();
    assert!(report2.rc_updated.is_empty());
    assert_eq!(fs::read_to_string(&zshrc).unwrap(), repaired);

    // Verify front-of-PATH precedence in a real POSIX shell even when ~/.trogdor/shims is
    // already present later in PATH behind /opt/homebrew/bin!
    #[cfg(unix)]
    {
        let block = move_rc_block_to_end("").unwrap();
        let script = format!(
            "HOME='{}'\nPATH='/opt/homebrew/bin:'\"$HOME/.trogdor/shims\"':/usr/bin'\n{block}\nprintf '%s' \"$PATH\"\n",
            home.display()
        );
        let out = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(script)
            .output()
            .unwrap();
        assert!(out.status.success());
        let resulting_path = String::from_utf8(out.stdout).unwrap();
        let expected_prefix = format!("{}:", shims_dir(&home).display());
        assert!(
            resulting_path.starts_with(&expected_prefix),
            "expected PATH to start with {expected_prefix}, got {resulting_path}"
        );
    }
}

#[cfg(unix)]
#[test]
fn inspect_status_diagnoses_missing_marker_shadowing_symlink_and_unbalanced_rc() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let data = root.join("data");
    let fake_trogdor = root.join("trogdor");
    let real_bin = root.join("homebrew-bin");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&real_bin).unwrap();
    make_exec(&fake_trogdor, "#!/bin/sh\nexit 0\n");
    for t in ShimTool::ALL {
        make_exec(&real_bin.join(t.binary_name()), "#!/bin/sh\nexit 0\n");
    }
    install_shims(&home, &fake_trogdor, None, &[]).unwrap();

    let shadowed_path = std::env::join_paths([real_bin.clone(), shims_dir(&home)]).unwrap();

    // 1) Missing marker in ~/.zshrc
    let zshrc = home.join(".zshrc");
    fs::write(&zshrc, "export FOO=1\n").unwrap();
    let st_missing = inspect_status(&data, &home, Some(shadowed_path.as_os_str()));
    assert_eq!(st_missing.master, MasterShimState::NeedsPath);
    assert!(
        st_missing
            .path_diagnostic
            .as_deref()
            .is_some_and(|d| d.contains("Fix PATH")),
        "expected Fix PATH diagnostic, got {:?}",
        st_missing.path_diagnostic
    );

    // 2) Marker present in the profile this shell inspects, but shadowed by real_bin.
    // macOS bash reads ~/.bash_profile. GitHub's macOS runner is bash, so a marker
    // written only to ~/.zshrc never counts and the missing-marker check wins.
    let primary = default_rc_targets(&home)
        .into_iter()
        .next()
        .expect("shell has an rc target");
    if fs::symlink_metadata(&primary).is_err() {
        fs::write(&primary, "export FOO=1\n").unwrap();
    }
    install_shims(&home, &fake_trogdor, None, std::slice::from_ref(&primary)).unwrap();
    // A later PATH edit still requires repair, even though the marker exists.
    let profile = fs::read_to_string(&primary).unwrap();
    fs::write(
        &primary,
        format!("{profile}export PATH=/opt/homebrew/bin:$PATH\n"),
    )
    .unwrap();
    let st_shadow = inspect_status(&data, &home, Some(shadowed_path.as_os_str()));
    assert_eq!(st_shadow.master, MasterShimState::NeedsPath);
    assert!(
        st_shadow
            .path_diagnostic
            .as_deref()
            .is_some_and(|d| d.contains("agy") && d.contains("homebrew-bin")),
        "expected shadowing blocker diagnostic, got {:?}",
        st_shadow.path_diagnostic
    );

    // 3) Unbalanced markers in that same profile
    fs::write(&primary, format!("export FOO=1\n{RC_MARKER_START}\n")).unwrap();
    let st_unbal = inspect_status(&data, &home, Some(shadowed_path.as_os_str()));
    assert!(
        st_unbal
            .path_diagnostic
            .as_deref()
            .is_some_and(|d| d.contains("unbalanced")),
        "expected unbalanced diagnostic, got {:?}",
        st_unbal.path_diagnostic
    );

    // 4) Symlinked primary profile
    #[cfg(unix)]
    {
        fs::remove_file(&primary).unwrap();
        let dot = root.join("dotfiles-rc");
        fs::write(&dot, "export FOO=1\n").unwrap();
        std::os::unix::fs::symlink(&dot, &primary).unwrap();
        let st_sym = inspect_status(&data, &home, Some(shadowed_path.as_os_str()));
        assert!(
            st_sym
                .path_diagnostic
                .as_deref()
                .is_some_and(|d| d.contains("symlink")),
            "expected symlink diagnostic, got {:?}",
            st_sym.path_diagnostic
        );

        // A symlinked primary rc is skipped. The snippet names the first regular file
        // this shell actually updates. macOS zsh includes ~/.zprofile; a bash Linux
        // runner does not, and then the symlinked ~/.zshrc stays the named target.
        let zprofile = home.join(".zprofile");
        fs::write(&zprofile, "export PATH=\"$HOME/.trogdor/shims:$PATH\"\n").unwrap();
        let st_sym_zprof = inspect_status(&data, &home, Some(shadowed_path.as_os_str()));
        let targets = default_rc_targets(&home);
        let chosen = targets
            .iter()
            .find(|p| {
                fs::symlink_metadata(p).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink())
            })
            .or_else(|| targets.first());
        let expected = chosen
            .and_then(|p| p.file_name())
            .and_then(|name| name.to_str())
            .filter(|name| name.starts_with('.'))
            .map(|name| format!("source ~/{name}"))
            .unwrap_or_else(shell_reload_snippet);
        assert_eq!(st_sym_zprof.reload_snippet, expected);
        if targets.iter().any(|p| p.ends_with(".zprofile")) {
            assert_eq!(st_sym_zprof.reload_snippet, "source ~/.zprofile");
        }
    }
}

#[cfg(unix)]
#[test]
fn repair_status_distinguishes_configured_shell_from_inherited_path_and_real_damage() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let data = root.join("data");
    let real = root.join("bin");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&real).unwrap();
    let fake_trogdor = root.join("trogdor");
    make_exec(&fake_trogdor, "#!/bin/sh\nexit 0\n");
    for tool in ShimTool::ALL {
        make_exec(&real.join(tool.binary_name()), "#!/bin/sh\nexit 0\n");
    }
    let old_path = std::env::join_paths([real.clone(), shims_dir(&home)]).unwrap();
    let current_path = std::env::join_paths([shims_dir(&home), real]).unwrap();
    let targets = default_rc_targets(&home);
    install_shims(&home, &fake_trogdor, None, &[]).unwrap();
    assert_eq!(
        inspect_status(&data, &home, Some(&old_path)).master,
        MasterShimState::NeedsPath
    );

    repair_shim_path(&home, &fake_trogdor, None, &targets).unwrap();
    let configured = inspect_status(&data, &home, Some(&old_path));
    assert_eq!(configured.master, MasterShimState::ShellConfigured);
    assert!(
        configured
            .path_diagnostic
            .unwrap()
            .contains("inherited a different PATH")
    );
    assert!(
        configured
            .tools
            .iter()
            .all(|t| matches!(t.path_state, PathResolutionState::Shadowed(_)))
    );
    assert_eq!(
        inspect_status(&data, &home, Some(&current_path)).master,
        MasterShimState::Active
    );

    let original = fs::read_to_string(&targets[0]).unwrap();
    for damaged in [
        format!("{original}export PATH=/other/bin:$PATH\n"),
        original.replace("*) export PATH=", "*) # export PATH="),
        format!("{original}{RC_MARKER_START}\n"),
    ] {
        fs::write(&targets[0], damaged).unwrap();
        assert_eq!(
            inspect_status(&data, &home, Some(&old_path)).master,
            MasterShimState::NeedsPath
        );
    }
    fs::write(&targets[0], &original).unwrap();
    // A missing script must never be excused as an old inherited PATH.
    fs::remove_file(shims_dir(&home).join("codex")).unwrap();
    assert_eq!(
        inspect_status(&data, &home, Some(&old_path)).master,
        MasterShimState::NeedsPath
    );
    repair_shim_path(&home, &fake_trogdor, None, &targets).unwrap();
    assert_eq!(
        inspect_status(&data, &home, Some(&old_path)).master,
        MasterShimState::ShellConfigured
    );

    #[cfg(unix)]
    {
        let dotfile = root.join("dotfile");
        fs::rename(&targets[0], &dotfile).unwrap();
        std::os::unix::fs::symlink(&dotfile, &targets[0]).unwrap();
        assert_eq!(
            inspect_status(&data, &home, Some(&old_path)).master,
            MasterShimState::NeedsPath
        );
    }
}

#[cfg(unix)]
#[test]
fn repair_shim_path_validates_all_rc_targets_before_mutating_any() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let fake_trogdor = root.join("trogdor");
    fs::create_dir_all(&home).unwrap();
    make_exec(&fake_trogdor, "#!/bin/sh\nexit 0\n");

    let rc_good = home.join(".zshrc");
    let rc_bad = home.join(".zprofile");
    let orig_good = "# clean zshrc\nexport FOO=1\n";
    fs::write(&rc_good, orig_good).unwrap();
    fs::write(&rc_bad, format!("# broken\n{RC_MARKER_START}\n")).unwrap();

    assert!(repair_shim_path(&home, &fake_trogdor, None, &[rc_good.clone(), rc_bad]).is_err());
    // First file must remain completely untouched because Phase 1 rejected the second file.
    assert_eq!(fs::read_to_string(&rc_good).unwrap(), orig_good);
}

#[cfg(windows)]
#[test]
fn windows_rejects_posix_shim_install_and_repair_before_writing_files() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let rc = home.join(".bashrc");
    fs::write(&rc, "# untouched\n").unwrap();
    let cli = home.join("missing-trogdor.exe");
    for result in [
        install_shims(&home, &cli, None, std::slice::from_ref(&rc)),
        repair_shim_path(&home, &cli, None, std::slice::from_ref(&rc)),
    ] {
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("require macOS or Linux")
        );
    }
    assert_eq!(fs::read_to_string(rc).unwrap(), "# untouched\n");
    assert!(!home.join(".trogdor").exists());
}

#[cfg(unix)]
#[test]
fn live_shim_inspection_uses_inherited_path_without_executing_profiles() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let data = root.join("data");
    let fake_trogdor = root.join("trogdor");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&data).unwrap();
    make_exec(&fake_trogdor, "#!/bin/sh\nexit 0\n");
    let hostile = "printf ran > \"$HOME/shell-started\"\nsleep 30\nexport PATH=/untrusted\n";
    let profiles = [
        ".zshenv",
        ".zshrc",
        ".zprofile",
        ".bashrc",
        ".bash_profile",
        ".profile",
    ];
    for name in profiles {
        fs::write(home.join(name), hostile).unwrap();
    }
    install_shims(&home, &fake_trogdor, None, &[]).unwrap();
    let inherited = std::env::var_os("PATH");
    let expected = inspect_status(&data, &home, inherited.as_deref());
    let (live, path) = inspect_status_live_with_path(&data, &home);
    assert_eq!(path, inherited);
    assert_eq!(live.master, expected.master);
    assert_eq!(live.path_diagnostic, expected.path_diagnostic);
    assert_eq!(inspect_status_live(&data, &home).master, expected.master);
    assert!(
        !home.join("shell-started").exists(),
        "Inspection executed a shell profile"
    );
    for name in profiles {
        assert_eq!(fs::read_to_string(home.join(name)).unwrap(), hostile);
    }
}
