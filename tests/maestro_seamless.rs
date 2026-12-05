#![cfg(unix)]

use rusqlite::Connection;
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};
use trogdor::{
    maestro::{
        MaestroRouteSource, MaestroSwitchOutcome, PendingMaestroSwitch, PendingMaestroSwitchKind,
        collect_maestro_fleet_with_cli, execute_maestro_agent_switch_with_cli,
        read_maestro_switch_history,
    },
    shim::{
        ActiveDefaults, MaestroTurnRecord, ShimTool, ToolDefault, clear_maestro_agent_route,
        is_turn_pid_alive, maestro_agent_routes_path, maestro_turns_dir, os_home_dir,
        read_maestro_agent_routes, read_maestro_turn_record, read_maestro_turn_records,
        record_maestro_turn, set_default, set_maestro_agent_auto_switch, set_maestro_agent_route,
        validate_maestro_agent_id,
    },
};

fn make_exec(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn dead_pid() -> u32 {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "exit 0"])
        .spawn()
        .unwrap();
    let pid = child.id();
    let _ = child.wait();
    pid
}

#[test]
fn maestro_per_agent_route_overrides_provider_default_and_records_turn_telemetry() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let data = root.join("data");
    let real_bin = root.join("real-bin");
    let claude_default = data.join("profiles/claude-default");
    let claude_pinned = data.join("profiles/claude-pinned");
    fs::create_dir_all(&claude_default).unwrap();
    fs::create_dir_all(&claude_pinned).unwrap();
    fs::create_dir_all(&real_bin).unwrap();

    make_exec(
        &real_bin.join("claude"),
        r#"#!/bin/sh
printf '{"ok":true,"cfg":"%s","agent":"%s","account":"%s","pid":%s,"argc":%s}\n' \
  "$CLAUDE_CONFIG_DIR" "$TROGDOR_MAESTRO_AGENT_ID" "$TROGDOR_SHIM_ACCOUNT" "$$" "$#"
"#,
    );

    let os_home = os_home_dir().expect("os home dir");
    let now = 1_780_000_000_000i64;

    set_default(
        &data,
        &os_home,
        ShimTool::Claude,
        ToolDefault {
            account_key: "private:claude:default".into(),
            label: "Claude Default".into(),
            env_home: claude_default.clone(),
            config_root: claude_default.clone(),
            set_at_ms: now,
        },
        None,
        now,
    )
    .unwrap();

    set_maestro_agent_route(
        &data,
        &os_home,
        "agent-alpha_01",
        ShimTool::Claude,
        ToolDefault {
            account_key: "private:claude:pinned".into(),
            label: "Claude Pinned".into(),
            env_home: claude_pinned.clone(),
            config_root: claude_pinned.clone(),
            set_at_ms: now,
        },
        true,
        now,
    )
    .unwrap();

    let routes_mode = fs::metadata(maestro_agent_routes_path(&data))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(routes_mode, 0o600);

    let bin = env!("CARGO_BIN_EXE_trogdor");
    let test_path = format!("{}:/usr/bin:/bin", real_bin.display());

    // Turn 1 for pinned Maestro agent: per-agent route beats active-defaults.json.
    let out1 = Command::new(bin)
        .env("HOME", &os_home)
        .env("PATH", &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "agent-alpha_01")
        .env("MAESTRO_CALLER_TAB_ID", "tab-7")
        .env("MAESTRO_QUERY_SOURCE", "user")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("TROGDOR_BYPASS_SHIM")
        .env_remove("TROGDOR_SHIM_BYPASS")
        .env_remove("TROGDOR_SHIM_PINNED_TOOL")
        .env_remove("TROGDOR_SHIM_DEPTH")
        .env_remove("TROGDOR_MAESTRO_AGENT_ID")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "claude",
            "--",
            "--print",
            "--verbose",
            "--output-format",
            "stream-json",
        ])
        .output()
        .unwrap();
    assert!(
        out1.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    assert!(
        out1.stderr.is_empty(),
        "expected empty stderr, got: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let parsed1: serde_json::Value = serde_json::from_slice(&out1.stdout).unwrap();
    assert_eq!(parsed1["ok"], true);
    assert_eq!(parsed1["cfg"], claude_pinned.to_str().unwrap());
    assert_eq!(parsed1["agent"], "agent-alpha_01");
    assert_eq!(parsed1["account"], "private:claude:pinned");
    assert_eq!(parsed1["argc"], 4);
    let child_pid1 = parsed1["pid"].as_u64().unwrap() as u32;

    let turn_file = maestro_turns_dir(&data).join("agent-alpha_01.json");
    let turn_mode = fs::metadata(&turn_file).unwrap().permissions().mode() & 0o777;
    assert_eq!(turn_mode, 0o600);
    let records = read_maestro_turn_records(&data);
    let rec1 = records
        .iter()
        .find(|r| r.agent_id == "agent-alpha_01")
        .expect("turn record written");
    assert_eq!(rec1.pid, child_pid1, "exec() must preserve exact PID");
    assert_eq!(rec1.turn_count, 1);
    assert_eq!(rec1.tab_id.as_deref(), Some("tab-7"));
    assert_eq!(rec1.query_source.as_deref(), Some("user"));
    assert_eq!(rec1.account_key.as_deref(), Some("private:claude:pinned"));
    assert_eq!(rec1.account_label.as_deref(), Some("Claude Pinned"));
    assert_eq!(rec1.config_root.as_deref(), Some(claude_pinned.as_path()));

    // Turn 2 for same agent increments turn_count.
    let out2 = Command::new(bin)
        .env("HOME", &os_home)
        .env("PATH", &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "agent-alpha_01")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("TROGDOR_BYPASS_SHIM")
        .env_remove("TROGDOR_SHIM_PINNED_TOOL")
        .env_remove("TROGDOR_SHIM_DEPTH")
        .env_remove("TROGDOR_MAESTRO_AGENT_ID")
        .args(["--data-dir", data.to_str().unwrap(), "shim", "claude", "--"])
        .output()
        .unwrap();
    assert!(out2.status.success());
    let rec2 = read_maestro_turn_records(&data)
        .into_iter()
        .find(|r| r.agent_id == "agent-alpha_01")
        .unwrap();
    assert_eq!(rec2.turn_count, 2);

    // Unpinned agent falls back to active-defaults.json.
    let out_beta = Command::new(bin)
        .env("HOME", &os_home)
        .env("PATH", &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "agent-beta")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("TROGDOR_BYPASS_SHIM")
        .env_remove("TROGDOR_SHIM_PINNED_TOOL")
        .env_remove("TROGDOR_SHIM_DEPTH")
        .env_remove("TROGDOR_MAESTRO_AGENT_ID")
        .args(["--data-dir", data.to_str().unwrap(), "shim", "claude", "--"])
        .output()
        .unwrap();
    assert!(out_beta.status.success());
    assert!(out_beta.stderr.is_empty());
    let parsed_beta: serde_json::Value = serde_json::from_slice(&out_beta.stdout).unwrap();
    assert_eq!(parsed_beta["cfg"], claude_default.to_str().unwrap());
    assert_eq!(parsed_beta["agent"], "agent-beta");
    assert_eq!(parsed_beta["account"], "private:claude:default");

    // Hostile / traversal agent IDs are rejected safely and never write outside maestro-turns/.
    for bad in ["../escape", "bad/id", "bad\\id", "", "a\nb", "with space"] {
        assert!(
            validate_maestro_agent_id(bad).is_err(),
            "expected err for {bad:?}"
        );
        assert!(
            record_maestro_turn(
                &data,
                &MaestroTurnRecord {
                    agent_id: bad.into(),
                    tab_id: None,
                    query_source: None,
                    tool: ShimTool::Claude,
                    account_key: None,
                    account_label: None,
                    config_root: None,
                    pid: std::process::id(),
                    turn_started_at_ms: now,
                    turn_count: 1,
                },
            )
            .is_err()
        );
    }

    let out_hostile = Command::new(bin)
        .env("HOME", &os_home)
        .env("PATH", &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "../escape")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("TROGDOR_BYPASS_SHIM")
        .env_remove("TROGDOR_SHIM_PINNED_TOOL")
        .env_remove("TROGDOR_SHIM_DEPTH")
        .env_remove("TROGDOR_MAESTRO_AGENT_ID")
        .args(["--data-dir", data.to_str().unwrap(), "shim", "claude", "--"])
        .output()
        .unwrap();
    assert!(out_hostile.status.success());
    let parsed_hostile: serde_json::Value = serde_json::from_slice(&out_hostile.stdout).unwrap();
    assert_eq!(parsed_hostile["cfg"], claude_default.to_str().unwrap());
    assert_eq!(parsed_hostile["agent"], "");
    assert!(!data.join("escape.json").exists());
}

#[test]
fn maestro_fleet_merges_cli_stats_db_groups_and_live_turn_pid() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let data = root.join("data");
    let maestro = root.join("maestro");
    let claude_pinned = data.join("profiles/claude-pinned");
    let codex_default = data.join("profiles/codex-default");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&maestro).unwrap();
    fs::create_dir_all(&claude_pinned).unwrap();
    fs::create_dir_all(&codex_default).unwrap();

    let now = trogdor::now_ms();
    let one_hour_ago = now - 3_600_000;
    let two_days_ago = now - 2 * 86_400_000;

    // 1. Groups file
    fs::write(
        maestro.join("maestro-groups.json"),
        serde_json::to_vec_pretty(&json!({
            "groups": [
                { "id": "group-core", "name": "CORE", "emoji": "🔥", "collapsed": false }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    // 2. stats.db with query_events
    let conn = Connection::open(maestro.join("stats.db")).unwrap();
    conn.execute_batch(
        "CREATE TABLE query_events (
            id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL,
            agent_type TEXT NOT NULL,
            source TEXT NOT NULL CHECK(source IN ('user', 'auto')),
            start_time INTEGER NOT NULL,
            duration INTEGER NOT NULL,
            project_path TEXT,
            tab_id TEXT,
            is_remote INTEGER,
            is_worktree INTEGER DEFAULT 0,
            input_tokens INTEGER,
            output_tokens INTEGER,
            cache_read_tokens INTEGER,
            cache_creation_tokens INTEGER,
            cost_usd REAL,
            user_name TEXT
        );",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO query_events (id, session_id, agent_type, source, start_time, duration, input_tokens, output_tokens, cache_read_tokens, cost_usd)
         VALUES ('q1', 'agent-live', 'claude-code', 'user', ?1, 2000, 1000, 500, 200, 0.12),
                ('q2', 'agent-live', 'claude-code', 'auto', ?2, 4000, 2000, 1000, 300, 0.28),
                ('q3', 'agent-busy-cli', 'codex', 'user', ?1, 1500, 500, 250, 0, 0.05)",
        rusqlite::params![one_hour_ago, two_days_ago],
    )
    .unwrap();
    drop(conn);

    // 3. Per-agent route + provider default + live PID turn record
    set_maestro_agent_route(
        &data,
        &home,
        "agent-live",
        ShimTool::Claude,
        ToolDefault {
            account_key: "private:claude:pinned".into(),
            label: "Claude Pro".into(),
            env_home: claude_pinned.clone(),
            config_root: claude_pinned.clone(),
            set_at_ms: now,
        },
        true,
        now,
    )
    .unwrap();

    let active_defaults = set_default(
        &data,
        &home,
        ShimTool::Codex,
        ToolDefault {
            account_key: "private:codex:default".into(),
            label: "Codex Main".into(),
            env_home: codex_default.clone(),
            config_root: codex_default.clone(),
            set_at_ms: now,
        },
        None,
        now,
    )
    .unwrap();

    record_maestro_turn(
        &data,
        &MaestroTurnRecord {
            agent_id: "agent-live".into(),
            tab_id: Some("tab-live".into()),
            query_source: Some("user".into()),
            tool: ShimTool::Claude,
            account_key: Some("private:claude:pinned".into()),
            account_label: Some("Claude Pro".into()),
            config_root: Some(claude_pinned.clone()),
            pid: std::process::id(),
            turn_started_at_ms: now,
            turn_count: 3,
        },
    )
    .unwrap();

    // 4. Fake maestro-cli executable script
    let fake_cli = root.join("fake-maestro-cli");
    make_exec(
        &fake_cli,
        &format!(
            r#"#!/bin/sh
if [ "$1" = "list" ] && [ "$2" = "agents" ]; then
  cat <<'EOF'
[
  {{
    "id": "agent-live",
    "name": "Alpha-Claude",
    "toolType": "claude-code",
    "cwd": "/tmp/alpha",
    "groupId": "group-core",
    "bookmarked": true,
    "sessionSshRemoteConfig": {{ "enabled": false }}
  }},
  {{
    "id": "agent-busy-cli",
    "name": "Beta-Codex",
    "toolType": "codex",
    "cwd": "/tmp/beta",
    "groupId": "group-core",
    "bookmarked": false,
    "sessionSshRemoteConfig": {{ "enabled": true }}
  }},
  {{
    "id": "agent-native",
    "name": "Gamma-Agy",
    "toolType": "antigravity",
    "cwd": "/tmp/gamma",
    "groupId": null,
    "bookmarked": false
  }}
]
EOF
  exit 0
fi
if [ "$1" = "session" ] && [ "$2" = "list" ]; then
  cat <<'EOF'
{{
  "success": true,
  "sessions": [
    {{
      "tabId": "t1",
      "agentId": "agent-live",
      "name": "Refactor Tab",
      "state": "idle",
      "active": true,
      "createdAt": {one_hour_ago}
    }},
    {{
      "tabId": "t2",
      "agentId": "agent-busy-cli",
      "name": "Main Tab",
      "state": "busy",
      "active": true,
      "createdAt": {one_hour_ago}
    }},
    {{
      "tabId": "t3",
      "agentId": "agent-busy-cli",
      "name": "Aux Tab",
      "state": "idle",
      "active": false,
      "createdAt": {two_days_ago}
    }}
  ]
}}
EOF
  exit 0
fi
exit 1
"#
        ),
    );

    let snap = collect_maestro_fleet_with_cli(
        &home,
        &data,
        &maestro,
        Some(&fake_cli),
        &active_defaults,
        now,
    );
    assert!(snap.maestro_installed);
    assert!(snap.maestro_running);
    assert_eq!(snap.total_configured, 3);
    assert_eq!(snap.running_count, 2);
    assert_eq!(snap.active_recent_count, 2);

    // Busy agents must sort ahead of idle agents.
    assert!(snap.agents[0].busy);
    assert!(snap.agents[1].busy);
    assert!(!snap.agents[2].busy);

    let live = snap.agents.iter().find(|a| a.id == "agent-live").unwrap();
    assert!(
        live.busy,
        "live PID must mark agent busy even when Maestro reports idle"
    );
    assert_eq!(live.in_flight_pid, Some(std::process::id()));
    assert_eq!(live.group_name.as_deref(), Some("CORE"));
    assert_eq!(live.group_emoji.as_deref(), Some("🔥"));
    assert_eq!(live.route_source, MaestroRouteSource::PinnedAgent);
    assert_eq!(live.bound_account_label.as_deref(), Some("Claude Pro"));
    assert_eq!(live.shim_turns, 3);
    assert_eq!(live.open_tabs, 1);
    assert_eq!(live.active_tab_title.as_deref(), Some("Refactor Tab"));
    assert_eq!(live.stats.total_turns, 2);
    assert_eq!(live.stats.turns_24h, 1);
    assert_eq!(live.stats.user_turns, 1);
    assert_eq!(live.stats.auto_turns, 1);
    assert_eq!(live.stats.total_input_tokens, 3000);
    assert_eq!(live.stats.total_output_tokens, 1500);
    assert_eq!(live.stats.total_cache_read_tokens, 500);
    assert!((live.stats.total_cost_usd - 0.40).abs() < 1e-6);
    assert_eq!(live.stats.avg_duration_ms, 3000);

    let busy_cli = snap
        .agents
        .iter()
        .find(|a| a.id == "agent-busy-cli")
        .unwrap();
    assert!(busy_cli.busy);
    assert!(busy_cli.remote);
    assert_eq!(busy_cli.in_flight_pid, None);
    assert_eq!(busy_cli.open_tabs, 2);
    assert_eq!(busy_cli.active_tab_title.as_deref(), Some("Main Tab"));
    assert_eq!(busy_cli.route_source, MaestroRouteSource::ProviderDefault);
    assert_eq!(busy_cli.bound_account_label.as_deref(), Some("Codex Main"));

    let native = snap.agents.iter().find(|a| a.id == "agent-native").unwrap();
    assert!(!native.busy);
    assert_eq!(native.route_source, MaestroRouteSource::NativeProfile);
    assert_eq!(
        native.bound_config_root.as_deref(),
        Some(home.join(".gemini/antigravity-cli").as_path())
    );

    // Fallback mode when Maestro CLI is unavailable reads maestro-sessions.json read-only.
    fs::write(
        maestro.join("maestro-sessions.json"),
        serde_json::to_vec_pretty(&json!({
            "sessions": [
                {
                    "id": "agent-offline",
                    "name": "Offline-Agent",
                    "toolType": "gemini-cli",
                    "cwd": "/tmp/offline",
                    "groupId": "group-core",
                    "state": "idle",
                    "bookmarked": true,
                    "aiLogs": [{"huge": "ignored-transcript-blob"}]
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    let offline = collect_maestro_fleet_with_cli(
        &home,
        &data,
        &maestro,
        None,
        &ActiveDefaults::empty(now),
        now,
    );
    assert!(offline.maestro_installed);
    assert!(!offline.maestro_running);
    assert_eq!(offline.total_configured, 1);
    assert_eq!(offline.agents[0].id, "agent-offline");
    assert_eq!(offline.agents[0].shim_tool, Some(ShimTool::Gemini));
    assert_eq!(offline.agents[0].group_name.as_deref(), Some("CORE"));
}

#[test]
fn maestro_between_turns_switch_defers_while_busy_and_applies_same_and_cross_provider_when_idle() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let data = root.join("data");
    let maestro = root.join("maestro");
    let claude_a = data.join("profiles/claude-a");
    let claude_b = data.join("profiles/claude-b");
    let codex_a = data.join("profiles/codex-a");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&maestro).unwrap();
    fs::create_dir_all(&claude_a).unwrap();
    fs::create_dir_all(&claude_b).unwrap();
    fs::create_dir_all(&codex_a).unwrap();

    let now = trogdor::now_ms();
    let agent_id = "agent-switch-01";

    let target_claude_a = ToolDefault {
        account_key: "private:claude:a".into(),
        label: "Claude A".into(),
        env_home: claude_a.clone(),
        config_root: claude_a.clone(),
        set_at_ms: now,
    };
    let target_claude_b = ToolDefault {
        account_key: "private:claude:b".into(),
        label: "Claude B".into(),
        env_home: claude_b.clone(),
        config_root: claude_b.clone(),
        set_at_ms: now,
    };
    let target_codex_a = ToolDefault {
        account_key: "private:codex:a".into(),
        label: "Codex A".into(),
        env_home: codex_a.clone(),
        config_root: codex_a.clone(),
        set_at_ms: now,
    };

    // Initial route: Claude A
    set_maestro_agent_route(
        &data,
        &home,
        agent_id,
        ShimTool::Claude,
        target_claude_a.clone(),
        true,
        now,
    )
    .unwrap();

    let argv_log = root.join("cli-argv.log");
    let fake_cli_ok = root.join("fake-cli-ok");
    make_exec(
        &fake_cli_ok,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = \"session\" ] && [ \"$2\" = \"list\" ]; then\n  printf '{{\"success\":true,\"sessions\":[{{\"agentId\":\"{agent_id}\",\"state\":\"idle\"}}]}}\\n'\n  exit 0\nfi\nfor a in \"$@\"; do printf '%s\\n' \"$a\" >> '{}'; done\nprintf '{{\"success\":true}}\\n'\n",
            argv_log.display()
        ),
    );

    let same_provider_switch = PendingMaestroSwitch {
        agent_id: agent_id.into(),
        agent_name: "Trogdor-Claude".into(),
        from_tool: ShimTool::Claude,
        from_account_label: "Claude A".into(),
        kind: PendingMaestroSwitchKind::SameProviderAccount {
            target: target_claude_b.clone(),
        },
        reason: "5h quota at 96%".into(),
        queued_at_ms: now,
        auto_triggered: true,
    };

    // 1. Deferred when Maestro reports busy.
    let deferred_flag = execute_maestro_agent_switch_with_cli(
        &home,
        &data,
        &maestro,
        Some(&fake_cli_ok),
        &same_provider_switch,
        true,
        now + 10,
    )
    .unwrap();
    assert!(matches!(
        deferred_flag,
        MaestroSwitchOutcome::DeferredBusy { .. }
    ));
    assert_eq!(
        read_maestro_agent_routes(&data).unwrap().unwrap().agents[agent_id]
            .target
            .account_key,
        "private:claude:a"
    );

    // 2. Deferred when agent_is_busy == false BUT turn PID is still alive!
    record_maestro_turn(
        &data,
        &MaestroTurnRecord {
            agent_id: agent_id.into(),
            tab_id: None,
            query_source: Some("user".into()),
            tool: ShimTool::Claude,
            account_key: Some("private:claude:a".into()),
            account_label: Some("Claude A".into()),
            config_root: Some(claude_a.clone()),
            pid: std::process::id(),
            turn_started_at_ms: now,
            turn_count: 1,
        },
    )
    .unwrap();

    let deferred_pid = execute_maestro_agent_switch_with_cli(
        &home,
        &data,
        &maestro,
        Some(&fake_cli_ok),
        &same_provider_switch,
        false,
        now + 20,
    )
    .unwrap();
    assert!(matches!(
        deferred_pid,
        MaestroSwitchOutcome::DeferredBusy { .. }
    ));
    assert_eq!(
        read_maestro_agent_routes(&data).unwrap().unwrap().agents[agent_id]
            .target
            .account_key,
        "private:claude:a"
    );
    assert!(!argv_log.exists());
    assert!(read_maestro_switch_history(&data).is_empty());

    // 3. Once the turn PID exits, same-provider switch applies cleanly.
    record_maestro_turn(
        &data,
        &MaestroTurnRecord {
            agent_id: agent_id.into(),
            tab_id: None,
            query_source: Some("user".into()),
            tool: ShimTool::Claude,
            account_key: Some("private:claude:a".into()),
            account_label: Some("Claude A".into()),
            config_root: Some(claude_a.clone()),
            pid: dead_pid(),
            turn_started_at_ms: now,
            turn_count: 1,
        },
    )
    .unwrap();

    let same_applied = execute_maestro_agent_switch_with_cli(
        &home,
        &data,
        &maestro,
        Some(&fake_cli_ok),
        &same_provider_switch,
        false,
        now + 30,
    )
    .unwrap();
    assert!(matches!(
        same_applied,
        MaestroSwitchOutcome::Applied {
            cross_provider: false,
            ..
        }
    ));
    assert_eq!(
        read_maestro_agent_routes(&data).unwrap().unwrap().agents[agent_id]
            .target
            .account_key,
        "private:claude:b"
    );

    // 4. Cross-provider switch invokes exact update-agent argv and persists route + history.
    let cross_switch = PendingMaestroSwitch {
        agent_id: agent_id.into(),
        agent_name: "Trogdor-Claude".into(),
        from_tool: ShimTool::Claude,
        from_account_label: "Claude B".into(),
        kind: PendingMaestroSwitchKind::CrossProvider {
            target_tool: ShimTool::Codex,
            target_account: target_codex_a.clone(),
            convert_context: true,
        },
        reason: "All Claude accounts exhausted".into(),
        queued_at_ms: now + 40,
        auto_triggered: true,
    };
    let cross_applied = execute_maestro_agent_switch_with_cli(
        &home,
        &data,
        &maestro,
        Some(&fake_cli_ok),
        &cross_switch,
        false,
        now + 50,
    )
    .unwrap();
    assert!(matches!(
        cross_applied,
        MaestroSwitchOutcome::Applied {
            cross_provider: true,
            ..
        }
    ));

    let logged_argv: Vec<String> = fs::read_to_string(&argv_log)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(
        logged_argv,
        vec![
            "update-agent",
            agent_id,
            "--provider",
            "codex",
            "--convert",
            "--accept-translation-limitations",
            "--json",
        ]
    );
    let route_after_cross =
        read_maestro_agent_routes(&data).unwrap().unwrap().agents[agent_id].clone();
    assert_eq!(route_after_cross.tool, ShimTool::Codex);
    assert_eq!(route_after_cross.target.account_key, "private:codex:a");

    // 5. Failing cross-provider update-agent rolls back maestro-agent-routes.json to Codex A!
    let fake_cli_fail = root.join("fake-cli-fail");
    make_exec(
        &fake_cli_fail,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = \"session\" ] && [ \"$2\" = \"list\" ]; then\n  printf '{{\"success\":true,\"sessions\":[{{\"agentId\":\"{agent_id}\",\"state\":\"idle\"}}]}}\\n'\n  exit 0\nfi\necho 'session locked by UI' >&2\nexit 1\n"
        ),
    );
    let failing_cross = PendingMaestroSwitch {
        agent_id: agent_id.into(),
        agent_name: "Trogdor-Claude".into(),
        from_tool: ShimTool::Codex,
        from_account_label: "Codex A".into(),
        kind: PendingMaestroSwitchKind::CrossProvider {
            target_tool: ShimTool::Claude,
            target_account: target_claude_a.clone(),
            convert_context: true,
        },
        reason: "Manual switch back".into(),
        queued_at_ms: now + 60,
        auto_triggered: false,
    };
    let err = execute_maestro_agent_switch_with_cli(
        &home,
        &data,
        &maestro,
        Some(&fake_cli_fail),
        &failing_cross,
        false,
        now + 70,
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("session locked by UI"),
        "unexpected error: {err}"
    );
    let rolled_back = read_maestro_agent_routes(&data).unwrap().unwrap().agents[agent_id].clone();
    assert_eq!(rolled_back.tool, ShimTool::Codex);
    assert_eq!(rolled_back.target.account_key, "private:codex:a");

    // 6. Verify persisted switch history (mode 0600, 3 entries: same ok, cross ok, cross fail).
    let history_path = data.join("maestro-switch-history.json");
    let history_mode = fs::metadata(&history_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(history_mode, 0o600);
    let history = read_maestro_switch_history(&data);
    assert_eq!(history.len(), 3);
    assert!(history[0].success && !history[0].cross_provider && history[0].mode == "auto");
    assert!(history[1].success && history[1].cross_provider && history[1].to_tool == "codex");
    assert!(!history[2].success && history[2].cross_provider && history[2].mode == "manual");
}

#[test]
fn leading_dash_agent_ids_and_corrupt_routes_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let data = root.join("data");
    let maestro = root.join("maestro");
    let claude_a = data.join("profiles/claude-a");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&maestro).unwrap();
    fs::create_dir_all(&claude_a).unwrap();
    let now = trogdor::now_ms();

    for bad_id in ["-h", "--provider", "--custom-path", "-agent", "_leading"] {
        assert!(
            validate_maestro_agent_id(bad_id).is_err(),
            "expected leading dash/non-alnum rejection for {bad_id:?}"
        );
        let switch = PendingMaestroSwitch {
            agent_id: bad_id.into(),
            agent_name: "Hostile".into(),
            from_tool: ShimTool::Claude,
            from_account_label: "Claude A".into(),
            kind: PendingMaestroSwitchKind::SameProviderAccount {
                target: ToolDefault {
                    account_key: "private:claude:a".into(),
                    label: "Claude A".into(),
                    env_home: claude_a.clone(),
                    config_root: claude_a.clone(),
                    set_at_ms: now,
                },
            },
            reason: "test".into(),
            queued_at_ms: now,
            auto_triggered: false,
        };
        assert!(
            execute_maestro_agent_switch_with_cli(
                &home, &data, &maestro, None, &switch, false, now
            )
            .is_err(),
            "execute switch must reject {bad_id:?}"
        );
    }

    // Corrupt maestro-agent-routes.json must cause clear_maestro_agent_route to fail closed (not wipe).
    let routes_file = maestro_agent_routes_path(&data);
    fs::write(&routes_file, b"{not-valid-json").unwrap();
    assert!(clear_maestro_agent_route(&data, "agent-1", now).is_err());
    assert_eq!(fs::read(&routes_file).unwrap(), b"{not-valid-json");

    // Unknown schema fields must be rejected by deny_unknown_fields.
    fs::write(
        &routes_file,
        br#"{"version":1,"updated_at_ms":1,"agents":{},"rogue":true}"#,
    )
    .unwrap();
    assert!(read_maestro_agent_routes(&data).is_err());
}

#[test]
fn hanging_grandchild_in_fake_maestro_cli_is_reaped_on_timeout_without_deadlock() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let data = root.join("data");
    let maestro = root.join("maestro");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&maestro).unwrap();

    let pid_file = root.join("grandchild.pid");
    let hanging_cli = root.join("hanging-cli");
    make_exec(
        &hanging_cli,
        &format!(
            "#!/bin/sh\nsleep 60 &\necho $! > '{}'\nwait\n",
            pid_file.display()
        ),
    );

    let start = std::time::Instant::now();
    let snap = collect_maestro_fleet_with_cli(
        &home,
        &data,
        &maestro,
        Some(&hanging_cli),
        &ActiveDefaults::empty(0),
        trogdor::now_ms(),
    );
    let elapsed = start.elapsed();

    assert!(
        !snap.maestro_running,
        "timed-out CLI must fall back cleanly"
    );
    assert!(
        elapsed < std::time::Duration::from_secs(15),
        "timeout must reap process group without waiting 60s on grandchild (took {elapsed:?})"
    );
    if let Ok(raw_pid) = fs::read_to_string(&pid_file)
        && let Ok(gpid) = raw_pid.trim().parse::<u32>()
    {
        // Give the kernel a brief moment to finalize SIGKILL on the grandchild.
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(
            !trogdor::shim::is_pid_alive(gpid),
            "grandchild PID {gpid} must be reaped on timeout"
        );
    }
}

#[test]
fn malformed_non_json_exit_zero_update_agent_fails_closed_and_rolls_back_route() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let data = root.join("data");
    let maestro = root.join("maestro");
    let claude_a = data.join("profiles/claude-a");
    let codex_a = data.join("profiles/codex-a");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&maestro).unwrap();
    fs::create_dir_all(&claude_a).unwrap();
    fs::create_dir_all(&codex_a).unwrap();
    let now = trogdor::now_ms();
    let agent_id = "agent-json-guard";

    set_maestro_agent_route(
        &data,
        &home,
        agent_id,
        ShimTool::Claude,
        ToolDefault {
            account_key: "private:claude:a".into(),
            label: "Claude A".into(),
            env_home: claude_a.clone(),
            config_root: claude_a.clone(),
            set_at_ms: now,
        },
        true,
        now,
    )
    .unwrap();

    let bad_json_cli = root.join("bad-json-cli");
    make_exec(
        &bad_json_cli,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = \"session\" ] && [ \"$2\" = \"list\" ]; then\n  printf '{{\"success\":true,\"sessions\":[{{\"agentId\":\"{agent_id}\",\"state\":\"idle\"}}]}}\\n'\n  exit 0\nfi\nprintf 'not-json-at-all\\n'\nexit 0\n"
        ),
    );

    let switch = PendingMaestroSwitch {
        agent_id: agent_id.into(),
        agent_name: "JsonGuard".into(),
        from_tool: ShimTool::Claude,
        from_account_label: "Claude A".into(),
        kind: PendingMaestroSwitchKind::CrossProvider {
            target_tool: ShimTool::Codex,
            target_account: ToolDefault {
                account_key: "private:codex:a".into(),
                label: "Codex A".into(),
                env_home: codex_a.clone(),
                config_root: codex_a.clone(),
                set_at_ms: now,
            },
            convert_context: true,
        },
        reason: "test".into(),
        queued_at_ms: now,
        auto_triggered: false,
    };

    let err = execute_maestro_agent_switch_with_cli(
        &home,
        &data,
        &maestro,
        Some(&bad_json_cli),
        &switch,
        false,
        now + 10,
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("invalid JSON"),
        "expected invalid JSON error, got: {err}"
    );
    let route = read_maestro_agent_routes(&data).unwrap().unwrap().agents[agent_id].clone();
    assert_eq!(route.tool, ShimTool::Claude);
    assert_eq!(route.target.account_key, "private:claude:a");

    // Exit 0 with non-null "error" field also fails closed and rolls back.
    let err_field_cli = root.join("err-field-cli");
    make_exec(
        &err_field_cli,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = \"session\" ] && [ \"$2\" = \"list\" ]; then\n  printf '{{\"success\":true,\"sessions\":[{{\"agentId\":\"{agent_id}\",\"state\":\"idle\"}}]}}\\n'\n  exit 0\nfi\nprintf '{{\"error\":\"context conversion refused\"}}\\n'\nexit 0\n"
        ),
    );
    let err2 = execute_maestro_agent_switch_with_cli(
        &home,
        &data,
        &maestro,
        Some(&err_field_cli),
        &switch,
        false,
        now + 20,
    )
    .unwrap_err();
    assert!(
        err2.to_string().contains("context conversion refused"),
        "expected error field rejection, got: {err2}"
    );
    let route2 = read_maestro_agent_routes(&data).unwrap().unwrap().agents[agent_id].clone();
    assert_eq!(route2.tool, ShimTool::Claude);
    assert_eq!(route2.target.account_key, "private:claude:a");
}

#[test]
fn auto_switch_opt_out_works_without_pinning_and_is_preserved_across_manual_switch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let data = root.join("data");
    let maestro = root.join("maestro");
    let claude_a = data.join("profiles/claude-a");
    let claude_b = data.join("profiles/claude-b");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&maestro).unwrap();
    fs::create_dir_all(&claude_a).unwrap();
    fs::create_dir_all(&claude_b).unwrap();
    let now = trogdor::now_ms();
    let agent_id = "agent-optout";

    let defaults = set_default(
        &data,
        &home,
        ShimTool::Claude,
        ToolDefault {
            account_key: "private:claude:a".into(),
            label: "Claude A".into(),
            env_home: claude_a.clone(),
            config_root: claude_a.clone(),
            set_at_ms: now,
        },
        None,
        now,
    )
    .unwrap();

    // Opt out an unpinned ProviderDefault agent: must NOT create a PinnedAgent route!
    let updated = set_maestro_agent_auto_switch(&data, agent_id, false, now + 1)
        .unwrap()
        .expect("opt-out persisted");
    assert!(
        !updated.agents.contains_key(agent_id),
        "toggling auto_switch on unpinned agent must not pin it"
    );
    assert!(updated.auto_switch_opt_out.contains(agent_id));

    let fake_cli = root.join("fake-cli");
    make_exec(
        &fake_cli,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = \"list\" ]; then\n  printf '[{{\"id\":\"{agent_id}\",\"name\":\"OptOut\",\"toolType\":\"claude-code\",\"cwd\":\"/tmp\"}}]\\n'\n  exit 0\nfi\nif [ \"$1\" = \"session\" ]; then\n  printf '{{\"success\":true,\"sessions\":[{{\"agentId\":\"{agent_id}\",\"state\":\"idle\"}}]}}\\n'\n  exit 0\nfi\nexit 1\n"
        ),
    );
    let snap =
        collect_maestro_fleet_with_cli(&home, &data, &maestro, Some(&fake_cli), &defaults, now + 2);
    assert_eq!(snap.agents.len(), 1);
    assert_eq!(
        snap.agents[0].route_source,
        MaestroRouteSource::ProviderDefault
    );
    assert!(
        !snap.agents[0].auto_switch,
        "fleet snapshot must respect auto_switch_opt_out for unpinned agents"
    );

    // Manual switch on this opted-out agent must preserve auto_switch = false!
    let manual_switch = PendingMaestroSwitch {
        agent_id: agent_id.into(),
        agent_name: "OptOut".into(),
        from_tool: ShimTool::Claude,
        from_account_label: "Claude A".into(),
        kind: PendingMaestroSwitchKind::SameProviderAccount {
            target: ToolDefault {
                account_key: "private:claude:b".into(),
                label: "Claude B".into(),
                env_home: claude_b.clone(),
                config_root: claude_b.clone(),
                set_at_ms: now + 3,
            },
        },
        reason: "Manual account switch".into(),
        queued_at_ms: now + 3,
        auto_triggered: false,
    };
    let outcome = execute_maestro_agent_switch_with_cli(
        &home,
        &data,
        &maestro,
        Some(&fake_cli),
        &manual_switch,
        false,
        now + 4,
    )
    .unwrap();
    assert!(matches!(outcome, MaestroSwitchOutcome::Applied { .. }));
    let saved = read_maestro_agent_routes(&data).unwrap().unwrap();
    assert!(
        !saved.agents[agent_id].auto_switch,
        "manual switch must preserve auto_switch = false opt-out"
    );
}

#[test]
fn session_list_failure_marks_agents_busy_fail_closed_and_defers_cross_provider_switch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let data = root.join("data");
    let maestro = root.join("maestro");
    let codex_a = data.join("profiles/codex-a");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&maestro).unwrap();
    fs::create_dir_all(&codex_a).unwrap();
    let now = trogdor::now_ms();
    let agent_id = "agent-unconfirmed";

    let cli = root.join("session-fail-cli");
    make_exec(
        &cli,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = \"list\" ]; then\n  printf '[{{\"id\":\"{agent_id}\",\"name\":\"Unconfirmed\",\"toolType\":\"claude-code\",\"cwd\":\"/tmp\"}}]\\n'\n  exit 0\nfi\nif [ \"$1\" = \"session\" ]; then\n  echo 'session list unavailable' >&2\n  exit 1\nfi\nprintf '{{\"success\":true}}\\n'\n"
        ),
    );

    let snap = collect_maestro_fleet_with_cli(
        &home,
        &data,
        &maestro,
        Some(&cli),
        &ActiveDefaults::empty(now),
        now,
    );
    assert!(snap.maestro_running);
    assert_eq!(snap.agents.len(), 1);
    assert!(
        snap.agents[0].busy,
        "agents must be marked busy fail-closed when session list fails"
    );
    assert!(
        snap.warnings
            .iter()
            .any(|w| w.contains("marking agents busy fail-closed")),
        "expected fail-closed warning, got: {:?}",
        snap.warnings
    );

    // Cross-provider switch must also defer fail-closed when live session list fails.
    let cross = PendingMaestroSwitch {
        agent_id: agent_id.into(),
        agent_name: "Unconfirmed".into(),
        from_tool: ShimTool::Claude,
        from_account_label: "Claude".into(),
        kind: PendingMaestroSwitchKind::CrossProvider {
            target_tool: ShimTool::Codex,
            target_account: ToolDefault {
                account_key: "private:codex:a".into(),
                label: "Codex A".into(),
                env_home: codex_a.clone(),
                config_root: codex_a.clone(),
                set_at_ms: now,
            },
            convert_context: true,
        },
        reason: "test".into(),
        queued_at_ms: now,
        auto_triggered: true,
    };
    let outcome = execute_maestro_agent_switch_with_cli(
        &home,
        &data,
        &maestro,
        Some(&cli),
        &cross,
        false,
        now + 10,
    )
    .unwrap();
    assert!(
        matches!(outcome, MaestroSwitchOutcome::DeferredBusy { .. }),
        "expected DeferredBusy when live session list fails, got: {outcome:?}"
    );
}

#[test]
fn failed_update_agent_scrubs_secrets_and_recycled_pid_is_not_treated_as_alive() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let data = root.join("data");
    let maestro = root.join("maestro");
    let codex_a = data.join("profiles/codex-a");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&maestro).unwrap();
    fs::create_dir_all(&codex_a).unwrap();
    let now = trogdor::now_ms();
    let agent_id = "agent-secret-scrub";

    let leaky_cli = root.join("leaky-cli");
    make_exec(
        &leaky_cli,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = \"session\" ] && [ \"$2\" = \"list\" ]; then\n  printf '{{\"success\":true,\"sessions\":[{{\"agentId\":\"{agent_id}\",\"state\":\"idle\"}}]}}\\n'\n  exit 0\nfi\necho 'auth failed: Bearer eyJsecret.jwt.token sk-ant-api03-SECRETKEY99 ghp_1234567890abcdef AKIAIOSFODNN7EXAMPLE xai-secret12345 AIzaSySecretKey12345' >&2\nexit 1\n"
        ),
    );

    let cross = PendingMaestroSwitch {
        agent_id: agent_id.into(),
        agent_name: "SecretTest".into(),
        from_tool: ShimTool::Claude,
        from_account_label: "Claude".into(),
        kind: PendingMaestroSwitchKind::CrossProvider {
            target_tool: ShimTool::Codex,
            target_account: ToolDefault {
                account_key: "private:codex:a".into(),
                label: "Codex A".into(),
                env_home: codex_a.clone(),
                config_root: codex_a.clone(),
                set_at_ms: now,
            },
            convert_context: true,
        },
        reason: "test".into(),
        queued_at_ms: now,
        auto_triggered: false,
    };

    let err = execute_maestro_agent_switch_with_cli(
        &home,
        &data,
        &maestro,
        Some(&leaky_cli),
        &cross,
        false,
        now + 10,
    )
    .unwrap_err();
    let err_str = err.to_string();
    let history_raw = fs::read_to_string(data.join("maestro-switch-history.json")).unwrap();
    for secret in [
        "eyJsecret.jwt.token",
        "sk-ant-api03-SECRETKEY99",
        "ghp_1234567890abcdef",
        "AKIAIOSFODNN7EXAMPLE",
        "xai-secret12345",
        "AIzaSySecretKey12345",
    ] {
        assert!(
            !err_str.contains(secret),
            "error leaked secret {secret}: {err_str}"
        );
        assert!(
            !history_raw.contains(secret),
            "switch history leaked secret {secret}: {history_raw}"
        );
    }
    assert!(err_str.contains("[REDACTED]"));

    // Verify direct turn record lookup and recycled-PID start-time check on macOS.
    let rec = MaestroTurnRecord {
        agent_id: agent_id.into(),
        tab_id: Some("tab\u{202E}1".into()),
        query_source: Some("user\u{2066}".into()),
        tool: ShimTool::Claude,
        account_key: Some("private:claude:a".into()),
        account_label: Some("Claude\u{202E}A".into()),
        config_root: None,
        pid: std::process::id(),
        turn_started_at_ms: 1_000_000, // Far before this test process started -> recycled PID!
        turn_count: 1,
    };
    record_maestro_turn(&data, &rec).unwrap();
    let loaded = read_maestro_turn_record(&data, agent_id).expect("direct turn lookup");
    assert_eq!(loaded.tab_id.as_deref(), Some("tab1"));
    assert_eq!(loaded.query_source.as_deref(), Some("user"));
    assert_eq!(loaded.account_label.as_deref(), Some("ClaudeA"));
    #[cfg(target_os = "macos")]
    assert!(
        !is_turn_pid_alive(&loaded),
        "recycled PID started long after turn_started_at_ms must not be considered alive"
    );
    let fresh_rec = MaestroTurnRecord {
        turn_started_at_ms: trogdor::now_ms(),
        ..loaded
    };
    assert!(
        is_turn_pid_alive(&fresh_rec),
        "live current PID started before turn_started_at_ms must be alive"
    );
}

#[cfg(unix)]
#[test]
fn same_provider_switch_rolls_over_active_maestro_tab_and_skips_dormant_auto_switches() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    let maestro = tmp.path().join("maestro");
    let agy_dest_home = home.join(".crew-homes/antigravity-drestablet");
    let agy_dest_cfg = agy_dest_home.join(".gemini/antigravity-cli");
    fs::create_dir_all(&agy_dest_cfg).unwrap();
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&maestro).unwrap();

    let argv_log = tmp.path().join("compact-argv.log");
    let fake_cli = tmp.path().join("fake-maestro-cli");
    make_exec(
        &fake_cli,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nprintf '{{\"success\":true}}\\n'\n",
            argv_log.display()
        ),
    );

    let now = trogdor::now_ms();
    let agent_id = "43da0ea0-ea27-4369-be47-81fa34febb9d";
    let target = ToolDefault {
        account_key: "crew:antigravity:antigravity-drestablet".into(),
        label: "AntiGravity-DresTablet".into(),
        env_home: agy_dest_home.clone(),
        config_root: agy_dest_cfg.clone(),
        set_at_ms: now,
    };

    // 1. Auto-switch on an agent with a recent active tab_id rolls over that exact tab via `tab compact`.
    record_maestro_turn(
        &data,
        &MaestroTurnRecord {
            agent_id: agent_id.into(),
            tab_id: Some("tab-active-123".into()),
            query_source: Some("user".into()),
            tool: ShimTool::Antigravity,
            account_key: Some("crew:antigravity:antigravity-local".into()),
            account_label: Some("Antigravity Local".into()),
            config_root: None,
            pid: dead_pid(),
            turn_started_at_ms: now - 5_000,
            turn_count: 1,
        },
    )
    .unwrap();

    let auto_active_switch = PendingMaestroSwitch {
        agent_id: agent_id.into(),
        agent_name: "Crew-AntiGravity".into(),
        from_tool: ShimTool::Antigravity,
        from_account_label: "Antigravity Local".into(),
        kind: PendingMaestroSwitchKind::SameProviderAccount {
            target: target.clone(),
        },
        reason: "100% used".into(),
        queued_at_ms: now,
        auto_triggered: true,
    };
    let outcome = execute_maestro_agent_switch_with_cli(
        &home,
        &data,
        &maestro,
        Some(&fake_cli),
        &auto_active_switch,
        false,
        now,
    )
    .unwrap();
    match outcome {
        MaestroSwitchOutcome::Applied { summary, .. } => {
            assert!(summary.contains("rolled over active Maestro tab"));
        }
        other => panic!("unexpected outcome: {other:?}"),
    }
    let lines: Vec<String> = fs::read_to_string(&argv_log)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(
        lines,
        vec!["tab compact tab-active-123 --background --json"]
    );

    // 2. Auto-switch on a dormant agent (stale turn >15m ago) updates route WITHOUT spamming `tab compact`.
    fs::write(&argv_log, "").unwrap();
    let dormant_id = "dormant-agent-001";
    record_maestro_turn(
        &data,
        &MaestroTurnRecord {
            agent_id: dormant_id.into(),
            tab_id: Some("tab-old-999".into()),
            query_source: Some("user".into()),
            tool: ShimTool::Antigravity,
            account_key: Some("crew:antigravity:antigravity-local".into()),
            account_label: Some("Antigravity Local".into()),
            config_root: None,
            pid: dead_pid(),
            turn_started_at_ms: now - 2 * 3_600_000,
            turn_count: 1,
        },
    )
    .unwrap();
    let auto_dormant_switch = PendingMaestroSwitch {
        agent_id: dormant_id.into(),
        agent_name: "Dormant-Agent".into(),
        from_tool: ShimTool::Antigravity,
        from_account_label: "Antigravity Local".into(),
        kind: PendingMaestroSwitchKind::SameProviderAccount {
            target: target.clone(),
        },
        reason: "100% used".into(),
        queued_at_ms: now,
        auto_triggered: true,
    };
    execute_maestro_agent_switch_with_cli(
        &home,
        &data,
        &maestro,
        Some(&fake_cli),
        &auto_dormant_switch,
        false,
        now,
    )
    .unwrap();
    assert!(fs::read_to_string(&argv_log).unwrap().trim().is_empty());

    // 3. Manual switch rolls over `active` even without a prior turn record, and rejects hostile tab_ids.
    let manual_switch = PendingMaestroSwitch {
        agent_id: dormant_id.into(),
        agent_name: "Dormant-Agent".into(),
        from_tool: ShimTool::Antigravity,
        from_account_label: "Antigravity Local".into(),
        kind: PendingMaestroSwitchKind::SameProviderAccount { target },
        reason: "Manual switch".into(),
        queued_at_ms: now,
        auto_triggered: false,
    };
    execute_maestro_agent_switch_with_cli(
        &home,
        &data,
        &maestro,
        Some(&fake_cli),
        &manual_switch,
        false,
        now,
    )
    .unwrap();
    let manual_lines: Vec<String> = fs::read_to_string(&argv_log)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(
        manual_lines,
        vec![format!(
            "tab compact active --agent {dormant_id} --background --json"
        )]
    );
}

#[test]
fn shim_exec_seamlessly_rolls_over_maestro_antigravity_cross_account_resume_and_guards_symlinks_and_nested_turns()
 {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let data = root.join("data");
    let real_bin = root.join("real-bin");
    let src_home = data.join("profiles/old-agy");
    let src_cfg = src_home.join(".gemini/antigravity-cli");
    let dst_home = data.join("profiles/tokenburner000");
    let dst_cfg = dst_home.join(".gemini/antigravity-cli");
    fs::create_dir_all(src_cfg.join("conversations")).unwrap();
    fs::create_dir_all(dst_cfg.join("conversations")).unwrap();
    fs::create_dir_all(&real_bin).unwrap();

    // Seed old session in `old-agy` with a real transcript + secret token (test-only UUID).
    let old_sid = "11111111-2222-3333-4444-555555555555";
    fs::write(
        src_cfg.join("conversations").join(format!("{old_sid}.db")),
        b"db",
    )
    .unwrap();
    let logs_dir = src_cfg
        .join("brain")
        .join(old_sid)
        .join(".system_generated/logs");
    fs::create_dir_all(&logs_dir).unwrap();
    fs::write(
        logs_dir.join("transcript.jsonl"),
        concat!(
            "{\"type\":\"USER_INPUT\",\"content\":\"Ship release v1.0 with key ghp_SECRETTOKEN1234567890abcdefghijklmnop\"}\n",
            "{\"type\":\"PLANNER_RESPONSE\",\"response\":\"Tag v1.0.0 is ready to push after final verification.\"}\n"
        ),
    )
    .unwrap();

    // Fake real `agy` records HOME, TROGDOR_SHIM_ACCOUNT, and exact argv.
    let captured_argv = root.join("captured-argv.txt");
    make_exec(
        &real_bin.join("agy"),
        &format!(
            r#"#!/bin/sh
printf 'HOME=%s\nACCOUNT=%s\nARGC=%s\n' "$HOME" "$TROGDOR_SHIM_ACCOUNT" "$#" > '{}'
for a in "$@"; do
  printf 'ARG=%s\n' "$a" >> '{}'
done
printf '{{"event":"result","result":{{"conversation_id":"new-conv-999","status":"success"}}}}\n'
"#,
            captured_argv.display(),
            captured_argv.display()
        ),
    );

    let os_home = os_home_dir().expect("os home dir");
    let now = 1_796_488_582_222i64;
    set_maestro_agent_route(
        &data,
        &os_home,
        "flashmob-agy-01",
        ShimTool::Antigravity,
        ToolDefault {
            account_key: "private:antigravity:tokenburner000".into(),
            label: "tokenburner000".into(),
            env_home: dst_home.clone(),
            config_root: dst_cfg.clone(),
            set_at_ms: now,
        },
        true,
        now,
    )
    .unwrap();

    let bin = env!("CARGO_BIN_EXE_trogdor");
    let test_path = format!("{}:/usr/bin:/bin", real_bin.display());

    // 1. Maestro turn resuming `old_sid` succeeds (exit 0), strips `--conversation`, injects redacted context,
    //    routes to `tokenburner000`, and records real turn attribution.
    let out = Command::new(bin)
        .env("HOME", &os_home)
        .env("PATH", &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "flashmob-agy-01")
        .env("MAESTRO_CALLER_TAB_ID", "tab-release-1")
        .env("MAESTRO_QUERY_SOURCE", "user")
        .env_remove("AGY_CONFIG_DIR")
        .env_remove("ANTIGRAVITY_APP_DATA_DIR")
        .env_remove("TROGDOR_BYPASS_SHIM")
        .env_remove("TROGDOR_SHIM_BYPASS")
        .env_remove("TROGDOR_SHIM_PINNED_TOOL")
        .env_remove("TROGDOR_SHIM_DEPTH")
        .env_remove("TROGDOR_MAESTRO_AGENT_ID")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "agy",
            "--",
            "--dangerously-skip-permissions",
            "--output-format",
            "stream-json",
            "--conversation",
            old_sid,
            "-p",
            "please push the tag",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "expected exit 0 seamless rollover, got {:?}, stderr={}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    let cap = fs::read_to_string(&captured_argv).unwrap();
    assert!(cap.contains(&format!("HOME={}", dst_home.display())));
    assert!(cap.contains("ACCOUNT=private:antigravity:tokenburner000"));
    assert!(
        !cap.contains("ARG=--conversation"),
        "old --conversation flag must be removed: {cap}"
    );
    assert!(
        cap.contains("Tag v1.0.0 is ready to push"),
        "carried-over assistant context must be present: {cap}"
    );
    assert!(
        !cap.contains("ghp_SECRETTOKEN1234567890abcdefghijklmnop"),
        "secrets in source transcript must be redacted: {cap}"
    );
    assert!(cap.contains("please push the tag"));

    let rec_before = read_maestro_turn_record(&data, "flashmob-agy-01").expect("turn recorded");
    assert_eq!(
        rec_before.account_key.as_deref(),
        Some("private:antigravity:tokenburner000")
    );
    assert_eq!(rec_before.tab_id.as_deref(), Some("tab-release-1"));

    // 2. Nested child `agy` invocation inside the turn (depth=1, pinned=antigravity) must NOT
    //    clobber the parent turn's account attribution or PID in maestro-turns/.
    let nested = Command::new(bin)
        .env("HOME", &dst_home)
        .env("PATH", &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "flashmob-agy-01")
        .env("MAESTRO_CALLER_TAB_ID", "tab-release-1")
        .env("TROGDOR_SHIM_DEPTH", "1")
        .env("TROGDOR_SHIM_PINNED_TOOL", "antigravity")
        .args(["--data-dir", data.to_str().unwrap(), "shim", "agy", "--"])
        .output()
        .unwrap();
    assert!(nested.status.success());
    let rec_after = read_maestro_turn_record(&data, "flashmob-agy-01").expect("turn preserved");
    assert_eq!(rec_after.pid, rec_before.pid);
    assert_eq!(rec_after.account_key, rec_before.account_key);
    assert_eq!(rec_after.turn_count, rec_before.turn_count);

    // 3. Hostile symlinked transcript escaping source profile must NOT leak outside file contents.
    let outside_secret = root.join("outside-secret.jsonl");
    fs::write(
        &outside_secret,
        "{\"type\":\"PLANNER_RESPONSE\",\"response\":\"LEAKED_OUTSIDE_FILE_PAYLOAD\"}\n",
    )
    .unwrap();
    let sym_sid = "sym-escape-session-01";
    fs::write(
        src_cfg.join("conversations").join(format!("{sym_sid}.db")),
        b"db",
    )
    .unwrap();
    let sym_logs = src_cfg
        .join("brain")
        .join(sym_sid)
        .join(".system_generated/logs");
    fs::create_dir_all(&sym_logs).unwrap();
    std::os::unix::fs::symlink(&outside_secret, sym_logs.join("transcript.jsonl")).unwrap();

    let sym_out = Command::new(bin)
        .env("HOME", &os_home)
        .env("PATH", &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "flashmob-agy-01")
        .env_remove("AGY_CONFIG_DIR")
        .env_remove("ANTIGRAVITY_APP_DATA_DIR")
        .env_remove("TROGDOR_BYPASS_SHIM")
        .env_remove("TROGDOR_SHIM_PINNED_TOOL")
        .env_remove("TROGDOR_SHIM_DEPTH")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "agy",
            "--",
            "--conversation",
            sym_sid,
            "-p",
            "check status",
        ])
        .output()
        .unwrap();
    assert!(sym_out.status.success());
    let sym_cap = fs::read_to_string(&captured_argv).unwrap();
    assert!(
        !sym_cap.contains("LEAKED_OUTSIDE_FILE_PAYLOAD"),
        "symlinked transcript outside profile must never be read: {sym_cap}"
    );
    assert!(sym_cap.contains("check status"));
}
