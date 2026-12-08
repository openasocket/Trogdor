#![cfg(unix)]

use std::{
    fs,
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
};
use trogdor::{
    maestro::{
        AGENT_CONFIGS_FILE, MaestroConnection, MaestroRolloverSupport, ToolWireState,
        detect_maestro_rollover_support, detect_maestro_rollover_support_at,
        detect_maestro_shim_status, disable_maestro_shims, enable_maestro_shims,
        maestro_backup_dir, maestro_tool_type,
    },
    shim::{ShimTool, install_shims, shims_dir},
};

fn root() -> PathBuf {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    // Leak the temp dir so paths stay valid for the test process.
    std::mem::forget(dir);
    path
}

fn make_exec(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn install(home: &Path) {
    let bin = home.join("bin").join("trogdor");
    make_exec(&bin, "#!/bin/sh\nexit 0\n");
    install_shims(home, &bin, None, &[]).unwrap();
}

fn write_config(maestro: &Path, body: &str) {
    fs::create_dir_all(maestro).unwrap();
    fs::write(maestro.join(AGENT_CONFIGS_FILE), body).unwrap();
}

fn read_config(maestro: &Path) -> String {
    fs::read_to_string(maestro.join(AGENT_CONFIGS_FILE)).unwrap()
}

fn backup_jsons(home: &Path) -> Vec<PathBuf> {
    let dir = maestro_backup_dir(home);
    if !dir.exists() {
        return Vec::new();
    }
    let mut paths: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension().is_some_and(|ext| ext == "json")
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("maestro-agent-configs."))
        })
        .collect();
    paths.sort();
    paths
}

fn tool(
    status: &trogdor::maestro::MaestroShimStatus,
    tool: ShimTool,
) -> &trogdor::maestro::ToolMaestroStatus {
    status
        .tools
        .iter()
        .find(|row| row.tool == tool)
        .unwrap_or_else(|| panic!("missing {}", tool.binary_name()))
}

#[test]
fn missing_maestro_dir_is_not_installed_and_enable_does_not_create_it() {
    let root = root();
    let home = root.join("home");
    let maestro = root.join("maestro");
    fs::create_dir_all(&home).unwrap();
    install(&home);

    let status = detect_maestro_shim_status(&home, &maestro).unwrap();
    assert_eq!(status.connection, MaestroConnection::NotInstalled);
    assert!(
        status
            .tools
            .iter()
            .all(|row| row.state == ToolWireState::Unavailable)
    );
    assert!(maestro_tool_type(ShimTool::Gemini) == "gemini-cli");

    let error = enable_maestro_shims(&home, &maestro).unwrap_err();
    assert!(
        error.to_string().contains("Maestro is not installed"),
        "{error}"
    );
    assert!(!maestro.exists());
    assert!(backup_jsons(&home).is_empty());

    let disabled = disable_maestro_shims(&home, &maestro).unwrap();
    assert_eq!(disabled.connection, MaestroConnection::NotInstalled);
    assert!(backup_jsons(&home).is_empty());
}

#[test]
fn enable_requires_installed_shims_and_does_not_touch_maestro() {
    let root = root();
    let home = root.join("home");
    let maestro = root.join("maestro");
    fs::create_dir_all(&home).unwrap();
    write_config(&maestro, "{}\n");
    let before = read_config(&maestro);

    let error = enable_maestro_shims(&home, &maestro).unwrap_err();
    assert!(
        error.to_string().contains("trogdor shims install"),
        "{error}"
    );
    assert_eq!(read_config(&maestro), before);
    assert!(backup_jsons(&home).is_empty());
}

#[test]
fn enable_preserves_unrelated_settings_and_disable_restores_prior_paths() {
    let root = root();
    let home = root.join("home");
    let maestro = root.join("maestro");
    fs::create_dir_all(&home).unwrap();
    install(&home);
    let sessions = maestro.join("maestro-sessions.json");
    let settings = maestro.join("maestro-settings.json");
    fs::create_dir_all(&maestro).unwrap();
    fs::write(&sessions, "{\"aiLogs\":true}\n").unwrap();
    fs::write(&settings, "{\"theme\":\"paper\"}\n").unwrap();
    write_config(
        &maestro,
        r#"{
  "uiScale": 1.25,
  "configs": {
    "gemini": { "model": "keep-me" },
    "antigravity": { "model": "", "customPath": "/opt/homebrew/bin/agy", "contextWindow": 1048576 },
    "claude-code": { "effort": "" },
    "opencode": { "model": "leave" }
  }
}
"#,
    );

    let disconnected = detect_maestro_shim_status(&home, &maestro).unwrap();
    assert_eq!(disconnected.connection, MaestroConnection::Disconnected);
    assert_eq!(
        tool(&disconnected, ShimTool::Antigravity).state,
        ToolWireState::Other("/opt/homebrew/bin/agy".into())
    );
    assert_eq!(
        tool(&disconnected, ShimTool::Claude).state,
        ToolWireState::Unset
    );

    let connected = enable_maestro_shims(&home, &maestro).unwrap();
    assert_eq!(connected.connection, MaestroConnection::Connected);
    assert!(
        connected
            .tools
            .iter()
            .all(|row| row.state == ToolWireState::Shimmed)
    );
    assert_eq!(backup_jsons(&home).len(), 1);
    let backup_mode = fs::metadata(backup_jsons(&home).first().unwrap())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(backup_mode, 0o600);
    let backup_dir_mode = fs::metadata(maestro_backup_dir(&home))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(backup_dir_mode, 0o700);

    let again = enable_maestro_shims(&home, &maestro).unwrap();
    assert_eq!(again.connection, MaestroConnection::Connected);
    assert_eq!(
        backup_jsons(&home).len(),
        1,
        "idempotent enable must not rewrite"
    );

    let value: serde_json::Value = serde_json::from_str(&read_config(&maestro)).unwrap();
    assert_eq!(value["uiScale"], 1.25);
    assert_eq!(value["configs"]["gemini"]["model"], "keep-me");
    assert!(value["configs"]["gemini"].get("customPath").is_none());
    assert_eq!(value["configs"]["opencode"]["model"], "leave");
    assert_eq!(value["configs"]["antigravity"]["model"], "");
    assert_eq!(value["configs"]["antigravity"]["contextWindow"], 1048576);
    assert_eq!(value["configs"]["claude-code"]["effort"], "");
    let agy = shims_dir(&home).join("agy");
    assert_eq!(
        value["configs"]["antigravity"]["customPath"],
        agy.to_str().unwrap()
    );
    assert_eq!(
        value["configs"]["gemini-cli"]["customPath"],
        shims_dir(&home).join("gemini").to_str().unwrap()
    );
    assert_eq!(fs::read(&sessions).unwrap(), b"{\"aiLogs\":true}\n");
    assert_eq!(fs::read(&settings).unwrap(), b"{\"theme\":\"paper\"}\n");

    // A model edit made while connected must survive disconnect.
    let mut edited = value.clone();
    edited["configs"]["codex"]["model"] = serde_json::Value::String("kept-model".into());
    fs::write(
        maestro.join(AGENT_CONFIGS_FILE),
        format!("{}\n", serde_json::to_string_pretty(&edited).unwrap()),
    )
    .unwrap();

    let restored = disable_maestro_shims(&home, &maestro).unwrap();
    assert_eq!(restored.connection, MaestroConnection::Disconnected);
    let after: serde_json::Value = serde_json::from_str(&read_config(&maestro)).unwrap();
    assert_eq!(after["uiScale"], 1.25);
    assert_eq!(after["configs"]["gemini"]["model"], "keep-me");
    assert_eq!(
        after["configs"]["antigravity"]["customPath"],
        "/opt/homebrew/bin/agy"
    );
    assert_eq!(after["configs"]["antigravity"]["contextWindow"], 1048576);
    assert_eq!(after["configs"]["claude-code"]["effort"], "");
    assert!(after["configs"]["claude-code"].get("customPath").is_none());
    assert!(after["configs"].get("grok").is_none());
    assert!(after["configs"].get("gemini-cli").is_none());
    assert_eq!(after["configs"]["codex"]["model"], "kept-model");
    assert!(after["configs"]["codex"].get("customPath").is_none());
    assert_eq!(after["configs"]["opencode"]["model"], "leave");
    assert_eq!(fs::read(&sessions).unwrap(), b"{\"aiLogs\":true}\n");
    assert_eq!(fs::read(&settings).unwrap(), b"{\"theme\":\"paper\"}\n");
}

#[test]
fn enable_then_disable_removes_a_config_trogdor_created() {
    let root = root();
    let home = root.join("home");
    let maestro = root.join("maestro");
    fs::create_dir_all(&maestro).unwrap();
    install(&home);
    let sessions = maestro.join("maestro-sessions.json");
    fs::write(&sessions, "sessions-stay\n").unwrap();

    assert_eq!(
        enable_maestro_shims(&home, &maestro).unwrap().connection,
        MaestroConnection::Connected
    );
    assert!(maestro.join(AGENT_CONFIGS_FILE).is_file());
    assert_eq!(
        disable_maestro_shims(&home, &maestro).unwrap().connection,
        MaestroConnection::Disconnected
    );
    assert!(
        !maestro.join(AGENT_CONFIGS_FILE).exists(),
        "created config should be removed when nothing else was in it"
    );
    assert_eq!(fs::read(&sessions).unwrap(), b"sessions-stay\n");
}

#[test]
fn partial_status_and_tilde_shim_path_count_as_wired() {
    let root = root();
    let home = root.join("home");
    let maestro = root.join("maestro");
    fs::create_dir_all(&home).unwrap();
    install(&home);
    let shim = shims_dir(&home).join("agy");
    write_config(
        &maestro,
        &format!(
            "{{\"configs\":{{\"antigravity\":{{\"customPath\":{}}}}}}}",
            serde_json::to_string(&shim).unwrap()
        ),
    );
    let partial = detect_maestro_shim_status(&home, &maestro).unwrap();
    assert_eq!(partial.connection, MaestroConnection::Partial);
    assert_eq!(
        tool(&partial, ShimTool::Antigravity).state,
        ToolWireState::Shimmed
    );
    assert_eq!(tool(&partial, ShimTool::Codex).state, ToolWireState::Unset);

    write_config(
        &maestro,
        "{\"configs\":{\"claude-code\":{\"customPath\":\"~/.trogdor/shims/claude\"}}}\n",
    );
    let tilde = detect_maestro_shim_status(&home, &maestro).unwrap();
    assert_eq!(tilde.connection, MaestroConnection::Partial);
    assert_eq!(tool(&tilde, ShimTool::Claude).state, ToolWireState::Shimmed);
}

#[test]
fn disable_without_a_backup_drops_only_the_shim_override() {
    let root = root();
    let home = root.join("home");
    let maestro = root.join("maestro");
    fs::create_dir_all(&home).unwrap();
    install(&home);
    let shim = shims_dir(&home).join("codex");
    write_config(
        &maestro,
        &format!(
            "{{\"keep\":true,\"configs\":{{\"codex\":{{\"model\":\"x\",\"customPath\":{}}},\"claude-code\":{{\"effort\":\"low\"}}}}}}",
            serde_json::to_string(&shim).unwrap()
        ),
    );
    let status = disable_maestro_shims(&home, &maestro).unwrap();
    assert_eq!(status.connection, MaestroConnection::Disconnected);
    let value: serde_json::Value = serde_json::from_str(&read_config(&maestro)).unwrap();
    assert_eq!(value["keep"], true);
    assert_eq!(value["configs"]["codex"]["model"], "x");
    assert!(value["configs"]["codex"].get("customPath").is_none());
    assert_eq!(value["configs"]["claude-code"]["effort"], "low");
}

#[test]
fn symlinks_and_corrupt_json_fail_closed() {
    let root = root();
    let home = root.join("home");
    let maestro = root.join("maestro");
    fs::create_dir_all(&home).unwrap();
    install(&home);
    fs::create_dir_all(&maestro).unwrap();

    let linked_dir = root.join("linked-maestro");
    symlink(&maestro, &linked_dir).unwrap();
    let error = detect_maestro_shim_status(&home, &linked_dir).unwrap_err();
    assert!(error.to_string().contains("symlink"), "{error}");

    write_config(&maestro, "{not json\n");
    let before = read_config(&maestro);
    let error = enable_maestro_shims(&home, &maestro).unwrap_err();
    assert!(error.to_string().contains("corrupt"), "{error}");
    assert_eq!(read_config(&maestro), before);
    assert!(backup_jsons(&home).is_empty());

    write_config(&maestro, "{\"configs\":[]}\n");
    let before = read_config(&maestro);
    let error = enable_maestro_shims(&home, &maestro).unwrap_err();
    assert!(error.to_string().contains("JSON object"), "{error}");
    assert_eq!(read_config(&maestro), before);
    assert!(backup_jsons(&home).is_empty());

    let elsewhere = root.join("real-config.json");
    fs::write(&elsewhere, "{\"uiScale\":2}\n").unwrap();
    let config = maestro.join(AGENT_CONFIGS_FILE);
    fs::remove_file(&config).unwrap();
    symlink(&elsewhere, &config).unwrap();
    let error = enable_maestro_shims(&home, &maestro).unwrap_err();
    assert!(error.to_string().contains("symbolic link"), "{error}");
    assert_eq!(fs::read(&elsewhere).unwrap(), b"{\"uiScale\":2}\n");
    assert!(backup_jsons(&home).is_empty());
}

#[test]
fn relative_roots_are_rejected() {
    let error =
        detect_maestro_shim_status(Path::new("home"), Path::new("/tmp/maestro")).unwrap_err();
    assert!(error.to_string().contains("absolute"), "{error}");
}

#[test]
fn rollover_capability_probe_detects_native_fallback_and_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let resources = dir.path().canonicalize().unwrap().join("Resources");
    fs::create_dir_all(&resources).unwrap();
    let cli = resources.join("maestro-cli.js");

    // Unknown for None, missing file, and directory.
    assert_eq!(
        detect_maestro_rollover_support_at(None),
        MaestroRolloverSupport::Unknown
    );
    assert_eq!(
        detect_maestro_rollover_support_at(Some(&cli)),
        MaestroRolloverSupport::Unknown
    );
    assert_eq!(
        detect_maestro_rollover_support_at(Some(&resources)),
        MaestroRolloverSupport::Unknown
    );

    // File without marker -> ShimAliasingFallback (even if sibling app.asar has the marker,
    // because the probe must never read app.asar).
    fs::write(&cli, "function buildChildProcessEnv() { return {}; }\n").unwrap();
    fs::write(resources.join("app.asar"), "MAESTRO_SESSION_ROLLOVER").unwrap();
    assert_eq!(
        detect_maestro_rollover_support_at(Some(&cli)),
        MaestroRolloverSupport::ShimAliasingFallback
    );

    // Marker straddling a 64 KiB chunk boundary -> NativeHandshake.
    let mut chunk_straddle = vec![b'a'; 64 * 1024 - 10];
    chunk_straddle.extend_from_slice(b"MAESTRO_SESSION_ROLLOVER");
    chunk_straddle.extend_from_slice(b"=1;\n");
    fs::write(&cli, &chunk_straddle).unwrap();
    let native = detect_maestro_rollover_support_at(Some(&cli));
    assert_eq!(native, MaestroRolloverSupport::NativeHandshake);
    assert_eq!(native.slug(), "native_handshake");
    assert_eq!(native.label(), "Native handshake");

    // Lowercase frame marker -> NativeHandshake.
    fs::write(&cli, "handleFrame({ type: 'maestro_session_rollover' });\n").unwrap();
    assert_eq!(
        detect_maestro_rollover_support_at(Some(&cli)),
        MaestroRolloverSupport::NativeHandshake
    );
}

#[test]
fn rollover_capability_probe_rejects_symlinks_and_respects_size_cap() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let real_dir = base.join("real");
    fs::create_dir_all(&real_dir).unwrap();
    let real_cli = real_dir.join("maestro-cli.js");
    fs::write(&real_cli, "process.env.MAESTRO_SESSION_ROLLOVER = '1';\n").unwrap();

    // Symlink to CLI file -> Unknown.
    let link_cli = base.join("link-cli.js");
    symlink(&real_cli, &link_cli).unwrap();
    assert_eq!(
        detect_maestro_rollover_support_at(Some(&link_cli)),
        MaestroRolloverSupport::Unknown
    );

    // Symlinked ancestor directory -> Unknown.
    let link_dir = base.join("link-dir");
    symlink(&real_dir, &link_dir).unwrap();
    assert_eq!(
        detect_maestro_rollover_support_at(Some(&link_dir.join("maestro-cli.js"))),
        MaestroRolloverSupport::Unknown
    );

    // Size cap enforcement: marker placed strictly past 32 MiB is not scanned (no OOM).
    let huge_cli = base.join("huge-maestro-cli.js");
    {
        let mut f = fs::File::create(&huge_cli).unwrap();
        let zero_mib = vec![b'x'; 1024 * 1024];
        for _ in 0..32 {
            f.write_all(&zero_mib).unwrap();
        }
        f.write_all(b"MAESTRO_SESSION_ROLLOVER").unwrap();
        f.flush().unwrap();
    }
    let capped = detect_maestro_rollover_support_at(Some(&huge_cli));
    assert_eq!(capped, MaestroRolloverSupport::ShimAliasingFallback);
    assert_eq!(capped.slug(), "shim_aliasing_fallback");
    assert_eq!(capped.label(), "Shim aliasing fallback");
}

#[test]
fn rollover_capability_probe_handles_installed_maestro_non_flakily() {
    let support = detect_maestro_rollover_support();
    assert!(matches!(
        support,
        MaestroRolloverSupport::NativeHandshake
            | MaestroRolloverSupport::ShimAliasingFallback
            | MaestroRolloverSupport::Unknown
    ));

    let installed = Path::new("/Applications/Maestro.app/Contents/Resources/maestro-cli.js");
    if fs::symlink_metadata(installed)
        .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.is_file())
    {
        let probed = detect_maestro_rollover_support_at(Some(installed));
        assert!(matches!(
            probed,
            MaestroRolloverSupport::NativeHandshake | MaestroRolloverSupport::ShimAliasingFallback
        ));
    }
}
