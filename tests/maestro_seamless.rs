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
        ActiveDefaults, MaestroSessionAlias, MaestroTurnRecord, ShimTool, ToolDefault,
        clear_maestro_agent_route, is_pid_alive, is_turn_pid_alive, maestro_agent_routes_path,
        maestro_session_alias_key, maestro_session_aliases_path, maestro_turns_dir, os_home_dir,
        read_maestro_agent_routes, read_maestro_session_aliases, read_maestro_turn_record,
        read_maestro_turn_records, record_maestro_turn, set_default, set_maestro_agent_auto_switch,
        set_maestro_agent_route, upsert_maestro_session_alias, validate_maestro_agent_id,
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
            "auto-run-status",
            "-a",
            agent_id,
            "--json",
            "update-agent",
            agent_id,
            "--provider",
            "codex",
            "--convert",
            "--accept-translation-limitations",
            "--json",
            "auto-run-status",
            "-a",
            agent_id,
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
        vec![
            "tab compact tab-active-123 --background --json".to_string(),
            format!("auto-run-status -a {agent_id} --json"),
        ]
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
        vec![
            format!("tab compact active --agent {dormant_id} --background --json"),
            format!("auto-run-status -a {dormant_id} --json"),
        ]
    );
}

#[test]
fn shim_exec_seamlessly_rolls_over_maestro_antigravity_cross_account_resume_and_guards_symlinks_and_nested_turns()
 {
    let dir = tempfile::tempdir().unwrap();
    let _kc_guard = trogdor::profiles::IsolatedKeychainGuard::new(dir.path());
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
            "--output-format",
            "stream-json",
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

fn clean_shim_cmd(bin: &str, os_home: &Path, test_path: &str) -> Command {
    let mut cmd = Command::new(bin);
    cmd.env("HOME", os_home)
        .env("PATH", test_path)
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .env_remove("AGY_CONFIG_DIR")
        .env_remove("ANTIGRAVITY_APP_DATA_DIR")
        .env_remove("GEMINI_CLI_HOME")
        .env_remove("GEMINI_CONFIG_DIR")
        .env_remove("GROK_HOME")
        .env_remove("TROGDOR_BYPASS_SHIM")
        .env_remove("TROGDOR_SHIM_BYPASS")
        .env_remove("TROGDOR_SHIM_PINNED_TOOL")
        .env_remove("TROGDOR_SHIM_DEPTH")
        .env_remove("TROGDOR_MAESTRO_AGENT_ID")
        .env_remove("MAESTRO_CALLER_AGENT_ID")
        .env_remove("MAESTRO_CALLER_TAB_ID")
        .env_remove("MAESTRO_QUERY_SOURCE")
        .env_remove("MAESTRO_SESSION_ROLLOVER");
    cmd
}

#[test]
fn option1_native_rollover_emits_control_frame_for_agy_codex_gemini_claude_and_upgrades_obsolete_alias()
 {
    let dir = tempfile::tempdir().unwrap();
    let _kc_guard = trogdor::profiles::IsolatedKeychainGuard::new(dir.path());
    let root = dir.path().canonicalize().unwrap();
    let data = root.join("data");
    let real_bin = root.join("real-bin");
    fs::create_dir_all(&real_bin).unwrap();
    let os_home = os_home_dir().expect("os home dir");
    let now = 1_796_500_000_000i64;
    let bin = env!("CARGO_BIN_EXE_trogdor");
    let test_path = format!("{}:/usr/bin:/bin", real_bin.display());

    // 1. Antigravity Option 1
    let agy_a = data.join("profiles/agy-a");
    let agy_a_cfg = agy_a.join(".gemini/antigravity-cli");
    let agy_b = data.join("profiles/agy-b");
    let agy_b_cfg = agy_b.join(".gemini/antigravity-cli");
    let agy_c = data.join("profiles/agy-c");
    let agy_c_cfg = agy_c.join(".gemini/antigravity-cli");
    fs::create_dir_all(agy_a_cfg.join("conversations")).unwrap();
    fs::create_dir_all(agy_b_cfg.join("conversations")).unwrap();
    fs::create_dir_all(agy_c_cfg.join("conversations")).unwrap();

    let agy_sid_a = "agy-orig-001";
    fs::write(
        agy_a_cfg
            .join("conversations")
            .join(format!("{agy_sid_a}.db")),
        b"db",
    )
    .unwrap();
    let agy_a_logs = agy_a_cfg
        .join("brain")
        .join(agy_sid_a)
        .join(".system_generated/logs");
    fs::create_dir_all(&agy_a_logs).unwrap();
    fs::write(
        agy_a_logs.join("transcript.jsonl"),
        "{\"type\":\"PLANNER_RESPONSE\",\"response\":\"CONTEXT_FROM_AGY_A\"}\n",
    )
    .unwrap();

    let agy_argv_log = root.join("agy-opt1.argv");
    make_exec(
        &real_bin.join("agy"),
        &format!(
            r#"#!/bin/sh
printf 'PID=%s\n' "$$" > '{}'
for a in "$@"; do printf 'ARG=%s\n' "$a" >> '{}'; done
printf '{{"event":"init","init":{{"model":"gemini-2.5-pro"}}}}\n'
printf '{{"event":"step_update","step_update":{{"conversation_id":"agy-fresh-001","status":"running"}}}}\n'
printf '{{"event":"result","result":{{"conversation_id":"agy-fresh-001","status":"success"}}}}\n'
"#,
            agy_argv_log.display(),
            agy_argv_log.display()
        ),
    );
    set_maestro_agent_route(
        &data,
        &os_home,
        "opt1-agy",
        ShimTool::Antigravity,
        ToolDefault {
            account_key: "private:antigravity:agy-b".into(),
            label: "Agy \"Quoted\" B".into(),
            env_home: agy_b.clone(),
            config_root: agy_b_cfg.clone(),
            set_at_ms: now,
        },
        true,
        now,
    )
    .unwrap();

    let agy_out = clean_shim_cmd(bin, &os_home, &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "opt1-agy")
        .env("MAESTRO_SESSION_ROLLOVER", "1")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "agy",
            "--",
            "--output-format",
            "stream-json",
            "--conversation",
            agy_sid_a,
            "-p",
            "continue agy",
        ])
        .output()
        .unwrap();
    assert!(
        agy_out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&agy_out.stderr)
    );
    let agy_stdout = String::from_utf8(agy_out.stdout).unwrap();
    let agy_lines: Vec<&str> = agy_stdout.lines().collect();
    assert_eq!(agy_lines.len(), 4, "stdout={agy_stdout}");
    let frame: serde_json::Value = serde_json::from_str(agy_lines[0]).unwrap();
    assert_eq!(
        frame,
        json!({
            "type": "maestro_session_rollover",
            "version": 1,
            "previous_session_id": agy_sid_a,
            "to_account": "Agy \"Quoted\" B",
        })
    );
    let child_init: serde_json::Value = serde_json::from_str(agy_lines[1]).unwrap();
    assert_eq!(child_init["event"], "init");
    let child_step: serde_json::Value = serde_json::from_str(agy_lines[2]).unwrap();
    assert_eq!(
        child_step["step_update"]["conversation_id"],
        "agy-fresh-001"
    );
    let child_res: serde_json::Value = serde_json::from_str(agy_lines[3]).unwrap();
    assert_eq!(child_res["result"]["conversation_id"], "agy-fresh-001");
    let agy_cap = fs::read_to_string(&agy_argv_log).unwrap();
    assert!(!agy_cap.contains("ARG=--conversation"));
    assert!(agy_cap.contains("CONTEXT_FROM_AGY_A"));
    assert!(agy_cap.contains("continue agy"));
    // Direct exec() preserves exact PID in maestro-turns record!
    let turn_rec = read_maestro_turn_record(&data, "opt1-agy").unwrap();
    assert!(agy_cap.contains(&format!("PID={}", turn_rec.pid)));
    // Option 1 must NEVER create an alias entry!
    assert!(
        read_maestro_session_aliases(&data).unwrap().is_none(),
        "Option 1 must not create maestro-session-aliases.json"
    );

    // 2. Codex Option 1
    let codex_a = data.join("profiles/codex-a");
    let codex_b = data.join("profiles/codex-b");
    fs::create_dir_all(codex_a.join("sessions/2026/12/08")).unwrap();
    fs::create_dir_all(codex_b.join("sessions")).unwrap();
    let codex_sid = "codex-orig-001";
    fs::write(
        codex_a
            .join("sessions/2026/12/08")
            .join(format!("rollout-2026-12-08-{codex_sid}.jsonl")),
        "{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"CONTEXT_FROM_CODEX_A\"}]}}\n",
    )
    .unwrap();
    let codex_argv_log = root.join("codex-opt1.argv");
    make_exec(
        &real_bin.join("codex"),
        &format!(
            r#"#!/bin/sh
: > '{}'
for a in "$@"; do printf 'ARG=%s\n' "$a" >> '{}'; done
printf '{{"type":"thread.started","thread_id":"codex-fresh-001"}}\n'
"#,
            codex_argv_log.display(),
            codex_argv_log.display()
        ),
    );
    set_maestro_agent_route(
        &data,
        &os_home,
        "opt1-codex",
        ShimTool::Codex,
        ToolDefault {
            account_key: "private:codex:codex-b".into(),
            label: "Codex B".into(),
            env_home: codex_b.clone(),
            config_root: codex_b.clone(),
            set_at_ms: now,
        },
        true,
        now,
    )
    .unwrap();
    let codex_out = clean_shim_cmd(bin, &os_home, &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "opt1-codex")
        .env("MAESTRO_SESSION_ROLLOVER", "1")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "codex",
            "--",
            "exec",
            "--json",
            "resume",
            codex_sid,
            "continue codex",
        ])
        .output()
        .unwrap();
    assert!(codex_out.status.success());
    let codex_lines: Vec<String> = String::from_utf8(codex_out.stdout)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(codex_lines.len(), 2);
    let c_frame: serde_json::Value = serde_json::from_str(&codex_lines[0]).unwrap();
    assert_eq!(c_frame["type"], "maestro_session_rollover");
    assert_eq!(c_frame["previous_session_id"], codex_sid);
    assert_eq!(c_frame["to_account"], "Codex B");
    let codex_cap = fs::read_to_string(&codex_argv_log).unwrap();
    assert!(!codex_cap.contains("ARG=resume"));
    assert!(codex_cap.contains("CONTEXT_FROM_CODEX_A"));
    assert!(codex_cap.contains("continue codex"));

    // 3. Gemini Option 1
    let gem_a = data.join("profiles/gem-a");
    let gem_a_cfg = gem_a.join(".gemini");
    let gem_b = data.join("profiles/gem-b");
    let gem_b_cfg = gem_b.join(".gemini");
    fs::create_dir_all(gem_a_cfg.join("tmp")).unwrap();
    fs::create_dir_all(gem_b_cfg.join("tmp")).unwrap();
    let gem_sid = "gem-orig-001";
    fs::write(gem_a_cfg.join("tmp").join(gem_sid), b"session").unwrap();
    let gem_argv_log = root.join("gem-opt1.argv");
    make_exec(
        &real_bin.join("gemini"),
        &format!(
            r#"#!/bin/sh
: > '{}'
for a in "$@"; do printf 'ARG=%s\n' "$a" >> '{}'; done
printf '{{"type":"init","session_id":"gem-fresh-001"}}\n'
"#,
            gem_argv_log.display(),
            gem_argv_log.display()
        ),
    );
    set_maestro_agent_route(
        &data,
        &os_home,
        "opt1-gem",
        ShimTool::Gemini,
        ToolDefault {
            account_key: "private:gemini:gem-b".into(),
            label: "Gemini B".into(),
            env_home: gem_b.clone(),
            config_root: gem_b_cfg.clone(),
            set_at_ms: now,
        },
        true,
        now,
    )
    .unwrap();
    let gem_out = clean_shim_cmd(bin, &os_home, &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "opt1-gem")
        .env("MAESTRO_SESSION_ROLLOVER", "1")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "gemini",
            "--",
            "--output-format=stream-json",
            "--resume",
            gem_sid,
            "-p",
            "continue gemini",
        ])
        .output()
        .unwrap();
    assert!(gem_out.status.success());
    let gem_lines: Vec<String> = String::from_utf8(gem_out.stdout)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(gem_lines.len(), 2);
    let g_frame: serde_json::Value = serde_json::from_str(&gem_lines[0]).unwrap();
    assert_eq!(g_frame["type"], "maestro_session_rollover");
    assert_eq!(g_frame["previous_session_id"], gem_sid);
    assert_eq!(g_frame["to_account"], "Gemini B");
    let gem_cap = fs::read_to_string(&gem_argv_log).unwrap();
    assert!(!gem_cap.contains("ARG=--resume"));
    assert!(gem_cap.contains("continue gemini"));

    // 4. Headless Claude Option 1 (with transcript harvest!)
    let cl_a = data.join("profiles/claude-a");
    let cl_b = data.join("profiles/claude-b");
    fs::create_dir_all(cl_a.join("projects/demo")).unwrap();
    fs::create_dir_all(cl_b.join("projects")).unwrap();
    let cl_sid = "claude-orig-001";
    fs::write(
        cl_a.join("projects/demo").join(format!("{cl_sid}.jsonl")),
        concat!(
            "{\"type\":\"user\",\"sessionId\":\"claude-orig-001\",\"message\":{\"role\":\"user\",\"content\":\"fix auth\"}}\n",
            "{\"type\":\"assistant\",\"sessionId\":\"claude-orig-001\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"CONTEXT_FROM_CLAUDE_A\"}]}}\n"
        ),
    )
    .unwrap();
    let cl_argv_log = root.join("claude-opt1.argv");
    make_exec(
        &real_bin.join("claude"),
        &format!(
            r#"#!/bin/sh
: > '{}'
for a in "$@"; do printf 'ARG=%s\n' "$a" >> '{}'; done
printf '{{"type":"system","session_id":"claude-fresh-001"}}\n'
"#,
            cl_argv_log.display(),
            cl_argv_log.display()
        ),
    );
    set_maestro_agent_route(
        &data,
        &os_home,
        "opt1-claude",
        ShimTool::Claude,
        ToolDefault {
            account_key: "private:claude:claude-b".into(),
            label: "Claude B".into(),
            env_home: cl_b.clone(),
            config_root: cl_b.clone(),
            set_at_ms: now,
        },
        true,
        now,
    )
    .unwrap();
    let cl_out = clean_shim_cmd(bin, &os_home, &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "opt1-claude")
        .env("MAESTRO_SESSION_ROLLOVER", "1")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "claude",
            "--",
            "--output-format",
            "stream-json",
            "--resume",
            cl_sid,
            "-p",
            "continue claude",
        ])
        .output()
        .unwrap();
    assert!(cl_out.status.success());
    let cl_lines: Vec<String> = String::from_utf8(cl_out.stdout)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(cl_lines.len(), 2);
    let cl_frame: serde_json::Value = serde_json::from_str(&cl_lines[0]).unwrap();
    assert_eq!(cl_frame["type"], "maestro_session_rollover");
    assert_eq!(cl_frame["previous_session_id"], cl_sid);
    assert_eq!(cl_frame["to_account"], "Claude B");
    let cl_cap = fs::read_to_string(&cl_argv_log).unwrap();
    assert!(!cl_cap.contains("ARG=--resume"));
    assert!(cl_cap.contains("CONTEXT_FROM_CLAUDE_A"));
    assert!(cl_cap.contains("continue claude"));
    assert!(read_maestro_session_aliases(&data).unwrap().is_none());

    // 5. Option 2 -> Option 1 upgrade: existing alias (agy_sid_a -> agy-b/agy-real-b) harvests
    //    latest transcript from B (NOT stale A!), emits control frame, and keeps alias intact
    //    across exec() so a retry still targets B instead of resurrecting stale A!
    let agy_real_b = "agy-real-b-777";
    fs::write(
        agy_b_cfg
            .join("conversations")
            .join(format!("{agy_real_b}.db")),
        b"db",
    )
    .unwrap();
    let agy_b_logs = agy_b_cfg
        .join("brain")
        .join(agy_real_b)
        .join(".system_generated/logs");
    fs::create_dir_all(&agy_b_logs).unwrap();
    fs::write(
        agy_b_logs.join("transcript.jsonl"),
        "{\"type\":\"PLANNER_RESPONSE\",\"response\":\"LATEST_CONTEXT_FROM_AGY_B\"}\n",
    )
    .unwrap();
    upsert_maestro_session_alias(
        &data,
        MaestroSessionAlias {
            tool: ShimTool::Antigravity,
            virtual_session_id: agy_sid_a.into(),
            real_session_id: agy_real_b.into(),
            account_key: "private:antigravity:agy-b".into(),
            config_root: agy_b_cfg.clone(),
            updated_at_ms: now + 10,
        },
    )
    .unwrap();
    set_maestro_agent_route(
        &data,
        &os_home,
        "opt1-agy",
        ShimTool::Antigravity,
        ToolDefault {
            account_key: "private:antigravity:agy-c".into(),
            label: "Agy C".into(),
            env_home: agy_c.clone(),
            config_root: agy_c_cfg.clone(),
            set_at_ms: now + 20,
        },
        true,
        now + 20,
    )
    .unwrap();
    let up_out = clean_shim_cmd(bin, &os_home, &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "opt1-agy")
        .env("MAESTRO_SESSION_ROLLOVER", "1")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "agy",
            "--",
            "--output-format",
            "stream-json",
            "--conversation",
            agy_sid_a,
            "-p",
            "upgrade to C",
        ])
        .output()
        .unwrap();
    assert!(up_out.status.success());
    let up_stdout = String::from_utf8(up_out.stdout).unwrap();
    let up_frame: serde_json::Value =
        serde_json::from_str(up_stdout.lines().next().unwrap()).unwrap();
    assert_eq!(up_frame["type"], "maestro_session_rollover");
    assert_eq!(up_frame["previous_session_id"], agy_sid_a);
    assert_eq!(up_frame["to_account"], "Agy C");
    let up_cap = fs::read_to_string(&agy_argv_log).unwrap();
    assert!(
        up_cap.contains("LATEST_CONTEXT_FROM_AGY_B"),
        "upgrade to Option 1 must harvest from latest aliased session B, not stale A: {up_cap}"
    );
    assert!(!up_cap.contains("CONTEXT_FROM_AGY_A"));
    let remaining = read_maestro_session_aliases(&data).unwrap().unwrap();
    let kept_alias = remaining
        .aliases
        .get(&maestro_session_alias_key(ShimTool::Antigravity, agy_sid_a))
        .expect("Option 2 -> Option 1 upgrade must keep alias intact across exec()");
    assert_eq!(kept_alias.real_session_id, agy_real_b);

    // Simulated retry on agy_sid_a (e.g. if exec/turn failed before Maestro rebound session ID)
    // must STILL target B (never resurrect stale A!).
    let retry_out = clean_shim_cmd(bin, &os_home, &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "opt1-agy")
        .env("MAESTRO_SESSION_ROLLOVER", "1")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "agy",
            "--",
            "--output-format",
            "stream-json",
            "--conversation",
            agy_sid_a,
            "-p",
            "retry upgrade to C",
        ])
        .output()
        .unwrap();
    assert!(retry_out.status.success());
    let retry_cap = fs::read_to_string(&agy_argv_log).unwrap();
    assert!(
        retry_cap.contains("LATEST_CONTEXT_FROM_AGY_B"),
        "simulated retry after Option 2 -> Option 1 upgrade must still harvest B, not stale A: {retry_cap}"
    );
    assert!(!retry_cap.contains("CONTEXT_FROM_AGY_A"));
}

#[test]
fn option2_aliased_streaming_proxy_handles_ab_turn2_chain_bc_bounce_ba_field_scope_nonjson_and_exit_code()
 {
    let dir = tempfile::tempdir().unwrap();
    let _kc_guard = trogdor::profiles::IsolatedKeychainGuard::new(dir.path());
    let root = dir.path().canonicalize().unwrap();
    let data = root.join("data");
    let real_bin = root.join("real-bin");
    fs::create_dir_all(&real_bin).unwrap();
    let os_home = os_home_dir().expect("os home dir");
    let now = 1_796_600_000_000i64;
    let bin = env!("CARGO_BIN_EXE_trogdor");
    let test_path = format!("{}:/usr/bin:/bin", real_bin.display());

    let agy_a = data.join("profiles/acct-a");
    let agy_a_cfg = agy_a.join(".gemini/antigravity-cli");
    let agy_b = data.join("profiles/acct-b");
    let agy_b_cfg = agy_b.join(".gemini/antigravity-cli");
    let agy_c = data.join("profiles/acct-c");
    let agy_c_cfg = agy_c.join(".gemini/antigravity-cli");
    fs::create_dir_all(agy_a_cfg.join("conversations")).unwrap();
    fs::create_dir_all(agy_b_cfg.join("conversations")).unwrap();
    fs::create_dir_all(agy_c_cfg.join("conversations")).unwrap();

    // Seed original session S_a on account A.
    let sid_a = "sess-a-orig-001";
    fs::write(
        agy_a_cfg.join("conversations").join(format!("{sid_a}.db")),
        b"db",
    )
    .unwrap();
    let logs_a = agy_a_cfg
        .join("brain")
        .join(sid_a)
        .join(".system_generated/logs");
    fs::create_dir_all(&logs_a).unwrap();
    fs::write(
        logs_a.join("transcript.jsonl"),
        "{\"type\":\"PLANNER_RESPONSE\",\"response\":\"STATE_ONLY_ON_ACCOUNT_A\"}\n",
    )
    .unwrap();

    // Fake `agy` inspects TROGDOR_SHIM_ACCOUNT, creates the real session file + transcript
    // for new sessions, emits non-JSON banner + real `agy --output-format stream-json` frames
    // (`event: "init"` with no top-level ID, `event: "step_update"`, non-result `assistant` frame
    // with nested `result.conversation_id` that must stay untouched, and `event: "result"`),
    // and respects FAKE_EXIT_CODE.
    let argv_log = root.join("opt2-agy.argv");
    make_exec(
        &real_bin.join("agy"),
        &format!(
            r#"#!/bin/sh
: > '{}'
RESUMED=""
PREV=""
for a in "$@"; do
  printf 'ARG=%s\n' "$a" >> '{}'
  if [ "$PREV" = "--conversation" ]; then
    RESUMED="$a"
  fi
  PREV="$a"
done
CFG="$HOME/.gemini/antigravity-cli"
if [ -n "$RESUMED" ]; then
  SID="$RESUMED"
else
  case "$TROGDOR_SHIM_ACCOUNT" in
    *acct-b) SID="sess-b-new-002"; MARKER="LATEST_WORK_ON_ACCOUNT_B" ;;
    *acct-c) SID="sess-c-new-003"; MARKER="LATEST_WORK_ON_ACCOUNT_C" ;;
    *acct-a) SID="sess-a-bounce-004"; MARKER="LATEST_WORK_ON_BOUNCE_A" ;;
    *) SID="sess-unknown-999"; MARKER="UNKNOWN" ;;
  esac
  mkdir -p "$CFG/conversations" "$CFG/brain/$SID/.system_generated/logs"
  printf 'db' > "$CFG/conversations/$SID.db"
  printf '{{"type":"PLANNER_RESPONSE","response":"%s"}}\n' "$MARKER" > "$CFG/brain/$SID/.system_generated/logs/transcript.jsonl"
fi
printf 'non-json diagnostic line mentioning %s\n' "$SID"
printf '{{"event":"init","init":{{"model":"gemini-2.5-pro"}}}}\n'
printf '{{"event":"step_update","step_update":{{"conversation_id":"%s","text":"Real ID inside step text is %s"}}}}\n' "$SID" "$SID"
printf '{{"event":"assistant","text":"Real ID inside text is %s","message":{{"content":"%s"}},"result":{{"conversation_id":"%s"}}}}\n' "$SID" "$SID" "$SID"
printf '{{"event":"result","result":{{"conversation_id":"%s","status":"success"}}}}\n' "$SID"
exit "${{FAKE_EXIT_CODE:-0}}"
"#,
            argv_log.display(),
            argv_log.display()
        ),
    );

    let set_route = |acct: &str, label: &str, home_p: &Path, cfg_p: &Path, ts: i64| {
        set_maestro_agent_route(
            &data,
            &os_home,
            "opt2-agy",
            ShimTool::Antigravity,
            ToolDefault {
                account_key: format!("private:antigravity:{acct}"),
                label: label.into(),
                env_home: home_p.to_path_buf(),
                config_root: cfg_p.to_path_buf(),
                set_at_ms: ts,
            },
            true,
            ts,
        )
        .unwrap();
    };

    // --- Turn 1: Rollover A -> B (no MAESTRO_SESSION_ROLLOVER) ---
    set_route("acct-b", "Account B", &agy_b, &agy_b_cfg, now);
    let out1 = clean_shim_cmd(bin, &os_home, &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "opt2-agy")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "agy",
            "--",
            "--output-format",
            "stream-json",
            "--conversation",
            sid_a,
            "-p",
            "turn 1 on B",
        ])
        .output()
        .unwrap();
    assert!(out1.status.success());
    let stdout1 = String::from_utf8(out1.stdout).unwrap();
    let lines1: Vec<&str> = stdout1.lines().collect();
    assert_eq!(lines1.len(), 5, "stdout1={stdout1}");
    assert_eq!(
        lines1[0], "non-json diagnostic line mentioning sess-b-new-002",
        "non-JSON line must pass through verbatim"
    );
    let init1: serde_json::Value = serde_json::from_str(lines1[1]).unwrap();
    assert_eq!(init1["event"], "init");
    assert!(init1.get("conversation_id").is_none());
    let step1: serde_json::Value = serde_json::from_str(lines1[2]).unwrap();
    assert_eq!(
        step1["step_update"]["conversation_id"], sid_a,
        "Maestro must see S_a in step_update.conversation_id!"
    );
    assert_eq!(
        step1["step_update"]["text"], "Real ID inside step text is sess-b-new-002",
        "step_update.text must NOT be mutated!"
    );
    let msg1: serde_json::Value = serde_json::from_str(lines1[3]).unwrap();
    assert_eq!(
        msg1["text"], "Real ID inside text is sess-b-new-002",
        "text field must NOT be mutated!"
    );
    assert_eq!(
        msg1["message"]["content"], "sess-b-new-002",
        "nested message.content must NOT be mutated!"
    );
    assert_eq!(
        msg1["result"]["conversation_id"], "sess-b-new-002",
        "nested result.conversation_id must NOT be mutated when event != result!"
    );
    let res1: serde_json::Value = serde_json::from_str(lines1[4]).unwrap();
    assert_eq!(
        res1["result"]["conversation_id"], sid_a,
        "Maestro must see S_a in event=result result.conversation_id!"
    );
    let cap1 = fs::read_to_string(&argv_log).unwrap();
    assert!(!cap1.contains("ARG=--conversation"));
    assert!(cap1.contains("STATE_ONLY_ON_ACCOUNT_A"));
    assert!(cap1.contains("turn 1 on B"));

    // Verify alias persisted with mode 0600.
    let alias_mode = fs::metadata(maestro_session_aliases_path(&data))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(alias_mode, 0o600);
    let store1 = read_maestro_session_aliases(&data).unwrap().unwrap();
    let entry1 = &store1.aliases[&maestro_session_alias_key(ShimTool::Antigravity, sid_a)];
    assert_eq!(entry1.real_session_id, "sess-b-new-002");
    assert_eq!(entry1.account_key, "private:antigravity:acct-b");

    // --- Turn 2: Steady-state Turn 2 on B (Maestro still passes S_a) ---
    let out2 = clean_shim_cmd(bin, &os_home, &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "opt2-agy")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "agy",
            "--",
            "--output-format",
            "stream-json",
            "--conversation",
            sid_a,
            "-p",
            "turn 2 on B verbatim",
        ])
        .output()
        .unwrap();
    assert!(out2.status.success());
    let cap2 = fs::read_to_string(&argv_log).unwrap();
    assert!(
        cap2.contains("ARG=--conversation\nARG=sess-b-new-002\n"),
        "Turn 2 on B must genuinely resume sess-b-new-002: {cap2}"
    );
    assert!(
        cap2.contains("ARG=-p\nARG=turn 2 on B verbatim\n"),
        "Turn 2 on B must preserve prompt verbatim (no rollover header): {cap2}"
    );
    let stdout2 = String::from_utf8(out2.stdout).unwrap();
    let lines2: Vec<&str> = stdout2.lines().collect();
    let step2: serde_json::Value = serde_json::from_str(lines2[2]).unwrap();
    assert_eq!(step2["step_update"]["conversation_id"], sid_a);
    let res2: serde_json::Value = serde_json::from_str(lines2[4]).unwrap();
    assert_eq!(res2["result"]["conversation_id"], sid_a);

    // --- Turn 3: Chain rollover B -> C (must harvest from B's S_b, NOT stale A's S_a!) ---
    set_route("acct-c", "Account C", &agy_c, &agy_c_cfg, now + 100);
    let out3 = clean_shim_cmd(bin, &os_home, &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "opt2-agy")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "agy",
            "--",
            "--output-format",
            "stream-json",
            "--conversation",
            sid_a,
            "-p",
            "turn 3 on C",
        ])
        .output()
        .unwrap();
    assert!(out3.status.success());
    let cap3 = fs::read_to_string(&argv_log).unwrap();
    assert!(!cap3.contains("ARG=--conversation"));
    assert!(
        cap3.contains("LATEST_WORK_ON_ACCOUNT_B"),
        "Chain B->C must harvest from B's transcript: {cap3}"
    );
    assert!(
        !cap3.contains("STATE_ONLY_ON_ACCOUNT_A"),
        "Chain B->C must NOT harvest stale A transcript: {cap3}"
    );
    let stdout3 = String::from_utf8(out3.stdout).unwrap();
    let lines3: Vec<&str> = stdout3.lines().collect();
    let step3: serde_json::Value = serde_json::from_str(lines3[2]).unwrap();
    assert_eq!(step3["step_update"]["conversation_id"], sid_a);
    let res3: serde_json::Value = serde_json::from_str(lines3[4]).unwrap();
    assert_eq!(res3["result"]["conversation_id"], sid_a);
    let store3 = read_maestro_session_aliases(&data).unwrap().unwrap();
    assert_eq!(
        store3.aliases[&maestro_session_alias_key(ShimTool::Antigravity, sid_a)].real_session_id,
        "sess-c-new-003"
    );

    // --- Turn 4: Bounce-back C -> A (S_a STILL exists on A, but alias points to C!) ---
    // Must harvest from C (NOT silently resume stale S_a!), create fresh S_a2, update alias,
    // keep returning S_a to Maestro, AND preserve non-zero child exit code 42!
    set_route("acct-a", "Account A", &agy_a, &agy_a_cfg, now + 200);
    let out4 = clean_shim_cmd(bin, &os_home, &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "opt2-agy")
        .env("FAKE_EXIT_CODE", "42")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "agy",
            "--",
            "--output-format",
            "stream-json",
            "--conversation",
            sid_a,
            "-p",
            "turn 4 bounce back to A",
        ])
        .output()
        .unwrap();
    assert_eq!(
        out4.status.code(),
        Some(42),
        "proxy must preserve child non-zero exit code 42"
    );
    let cap4 = fs::read_to_string(&argv_log).unwrap();
    assert!(!cap4.contains("ARG=--conversation"));
    assert!(
        cap4.contains("LATEST_WORK_ON_ACCOUNT_C"),
        "Bounce-back C->A must harvest from C's transcript, not resume stale A: {cap4}"
    );
    assert!(!cap4.contains("STATE_ONLY_ON_ACCOUNT_A"));
    let stdout4 = String::from_utf8(out4.stdout).unwrap();
    let lines4: Vec<&str> = stdout4.lines().collect();
    let step4: serde_json::Value = serde_json::from_str(lines4[2]).unwrap();
    assert_eq!(step4["step_update"]["conversation_id"], sid_a);
    let res4: serde_json::Value = serde_json::from_str(lines4[4]).unwrap();
    assert_eq!(res4["result"]["conversation_id"], sid_a);
    let store4 = read_maestro_session_aliases(&data).unwrap().unwrap();
    let entry4 = &store4.aliases[&maestro_session_alias_key(ShimTool::Antigravity, sid_a)];
    assert_eq!(entry4.real_session_id, "sess-a-bounce-004");
    assert_eq!(entry4.account_key, "private:antigravity:acct-a");
}

#[test]
fn option2_proxy_forwards_sigterm_and_keeps_grok_interactive_and_non_maestro_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let _kc_guard = trogdor::profiles::IsolatedKeychainGuard::new(dir.path());
    let root = dir.path().canonicalize().unwrap();
    let data = root.join("data");
    let real_bin = root.join("real-bin");
    fs::create_dir_all(&real_bin).unwrap();
    let os_home = os_home_dir().expect("os home dir");
    let now = 1_796_700_000_000i64;
    let bin = env!("CARGO_BIN_EXE_trogdor");
    let test_path = format!("{}:/usr/bin:/bin", real_bin.display());

    // 1. SIGTERM forwarding + early alias persistence mid-turn!
    let cl_a = data.join("profiles/cl-a");
    let cl_b = data.join("profiles/cl-b");
    fs::create_dir_all(cl_a.join("sessions")).unwrap();
    fs::create_dir_all(cl_b.join("sessions")).unwrap();
    let cl_sid_a = "claude-sig-a";
    fs::write(
        cl_a.join("sessions").join(format!("{cl_sid_a}.json")),
        b"{}",
    )
    .unwrap();
    let child_pid_file = root.join("claude-child.pid");
    let ready_file = root.join("claude-child.ready");
    make_exec(
        &real_bin.join("claude"),
        &format!(
            r#"#!/bin/sh
echo "$$" > '{}'
printf '{{"type":"system","session_id":"claude-sig-b-new"}}\n'
touch '{}'
exec sleep 30
"#,
            child_pid_file.display(),
            ready_file.display()
        ),
    );
    set_maestro_agent_route(
        &data,
        &os_home,
        "sig-claude",
        ShimTool::Claude,
        ToolDefault {
            account_key: "private:claude:cl-b".into(),
            label: "Claude B".into(),
            env_home: cl_b.clone(),
            config_root: cl_b.clone(),
            set_at_ms: now,
        },
        true,
        now,
    )
    .unwrap();

    let mut proxy_child = clean_shim_cmd(bin, &os_home, &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "sig-claude")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "claude",
            "--",
            "--output-format",
            "stream-json",
            "--resume",
            cl_sid_a,
            "-p",
            "long task",
        ])
        .spawn()
        .unwrap();

    // Wait until the real child emitted its init frame and alias was persisted mid-turn!
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if ready_file.exists()
            && read_maestro_session_aliases(&data)
                .ok()
                .flatten()
                .is_some_and(|s| {
                    s.aliases
                        .contains_key(&maestro_session_alias_key(ShimTool::Claude, cl_sid_a))
                })
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let mid_aliases = read_maestro_session_aliases(&data)
        .unwrap()
        .expect("alias must be persisted mid-turn immediately upon first sighting");
    assert_eq!(
        mid_aliases.aliases[&maestro_session_alias_key(ShimTool::Claude, cl_sid_a)].real_session_id,
        "claude-sig-b-new"
    );

    // Send SIGTERM to the proxy process (simulating Maestro Stop button).
    let proxy_pid = proxy_child.id() as libc::pid_t;
    unsafe {
        libc::kill(proxy_pid, libc::SIGTERM);
    }
    let start_wait = std::time::Instant::now();
    let status = proxy_child.wait().unwrap();
    assert!(
        start_wait.elapsed() < std::time::Duration::from_secs(5),
        "SIGTERM must be forwarded immediately without waiting 30s"
    );
    assert!(!status.success());
    let real_child_pid: u32 = fs::read_to_string(&child_pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(
        !is_pid_alive(real_child_pid),
        "forwarded SIGTERM must terminate child PID {real_child_pid}"
    );

    // 2. Grok MUST stay fail-closed in both Option 1 and Option 2!
    let grok_a = data.join("profiles/grok-a");
    let grok_a_cfg = grok_a.join(".grok");
    let grok_b = data.join("profiles/grok-b");
    let grok_b_cfg = grok_b.join(".grok");
    fs::create_dir_all(grok_a_cfg.join("sessions/grok-sess-1")).unwrap();
    fs::create_dir_all(grok_b_cfg.join("sessions")).unwrap();
    make_exec(&real_bin.join("grok"), "#!/bin/sh\nexit 0\n");
    set_maestro_agent_route(
        &data,
        &os_home,
        "fail-grok",
        ShimTool::Grok,
        ToolDefault {
            account_key: "private:grok:grok-b".into(),
            label: "Grok B".into(),
            env_home: grok_b.clone(),
            config_root: grok_b_cfg.clone(),
            set_at_ms: now,
        },
        true,
        now,
    )
    .unwrap();
    for native_flag in [None, Some("1")] {
        let mut c = clean_shim_cmd(bin, &os_home, &test_path);
        c.env("MAESTRO_CALLER_AGENT_ID", "fail-grok");
        if let Some(v) = native_flag {
            c.env("MAESTRO_SESSION_ROLLOVER", v);
        }
        let g_out = c
            .args([
                "--data-dir",
                data.to_str().unwrap(),
                "shim",
                "grok",
                "--",
                "--output-format",
                "stream-json",
                "--resume",
                "grok-sess-1",
                "-p",
                "hi",
            ])
            .output()
            .unwrap();
        assert_eq!(
            g_out.status.code(),
            Some(2),
            "Grok must stay fail-closed (native={native_flag:?})"
        );
    }

    // 3. Interactive Claude (no -p) and non-Maestro CLI Claude remain fail-closed!
    let int_out = clean_shim_cmd(bin, &os_home, &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "sig-claude")
        .env("MAESTRO_SESSION_ROLLOVER", "1")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "claude",
            "--",
            "--resume",
            cl_sid_a,
        ])
        .output()
        .unwrap();
    assert_eq!(int_out.status.code(), Some(2));

    set_default(
        &data,
        &os_home,
        ShimTool::Claude,
        ToolDefault {
            account_key: "private:claude:cl-b".into(),
            label: "Claude B".into(),
            env_home: cl_b.clone(),
            config_root: cl_b.clone(),
            set_at_ms: now,
        },
        None,
        now,
    )
    .unwrap();
    let cli_out = clean_shim_cmd(bin, &os_home, &test_path)
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "claude",
            "--",
            "--output-format",
            "stream-json",
            "--resume",
            cl_sid_a,
            "-p",
            "hi",
        ])
        .output()
        .unwrap();
    assert_eq!(cli_out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&cli_out.stderr).contains("TROGDOR_BYPASS_SHIM=1"));
}

#[test]
fn option2_codex_flags_after_resume_deleted_alias_fail_closed_and_broken_pipe_termination() {
    use std::io::{BufRead, BufReader};

    let dir = tempfile::tempdir().unwrap();
    let _kc_guard = trogdor::profiles::IsolatedKeychainGuard::new(dir.path());
    let root = dir.path().canonicalize().unwrap();
    let data = root.join("data");
    let real_bin = root.join("real-bin");
    fs::create_dir_all(&real_bin).unwrap();
    let os_home = os_home_dir().expect("os home dir");
    let now = 1_796_800_000_000i64;
    let bin = env!("CARGO_BIN_EXE_trogdor");
    let test_path = format!("{}:/usr/bin:/bin", real_bin.display());

    // 1. Codex Option 2 end-to-end with flags after `resume`:
    //    `codex exec --json resume -m gpt-5.3-codex <id> -- <prompt>`
    let codex_a = data.join("profiles/codex-flag-a");
    let codex_b = data.join("profiles/codex-flag-b");
    let codex_c = data.join("profiles/codex-flag-c");
    fs::create_dir_all(codex_a.join("sessions/2026/12/08")).unwrap();
    fs::create_dir_all(codex_b.join("sessions")).unwrap();
    fs::create_dir_all(codex_c.join("sessions")).unwrap();

    let codex_sid_a = "019ab123-4567-7890-abcd-ef0123456789";
    fs::write(
        codex_a
            .join("sessions/2026/12/08")
            .join(format!("rollout-2026-12-08-{codex_sid_a}.jsonl")),
        "{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"CODEX_A_CONTEXT_MARKER\"}]}}\n",
    )
    .unwrap();

    let codex_argv_log = root.join("codex-opt2.argv");
    make_exec(
        &real_bin.join("codex"),
        &format!(
            r#"#!/bin/sh
: > '{}'
for a in "$@"; do printf 'ARG=%s\n' "$a" >> '{}'; done
if printf '%s\n' "$@" | grep -qx 'resume'; then
  SID="codex-b-real-002"
else
  SID="codex-b-real-002"
  mkdir -p "$CODEX_HOME/sessions/2026/12/08"
  printf '{{"type":"response_item","payload":{{"type":"message","role":"assistant","content":[{{"type":"output_text","text":"CODEX_B_CONTEXT_MARKER"}}]}}}}\n' > "$CODEX_HOME/sessions/2026/12/08/rollout-2026-12-08-$SID.jsonl"
fi
printf '{{"type":"thread.started","thread_id":"%s"}}\n' "$SID"
"#,
            codex_argv_log.display(),
            codex_argv_log.display()
        ),
    );

    set_maestro_agent_route(
        &data,
        &os_home,
        "opt2-codex",
        ShimTool::Codex,
        ToolDefault {
            account_key: "private:codex:codex-flag-b".into(),
            label: "Codex B".into(),
            env_home: codex_b.clone(),
            config_root: codex_b.clone(),
            set_at_ms: now,
        },
        true,
        now,
    )
    .unwrap();

    // Turn 1: A -> B rollover with `-m gpt-5.3-codex` after `resume`.
    let c_out1 = clean_shim_cmd(bin, &os_home, &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "opt2-codex")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "codex",
            "--",
            "exec",
            "--json",
            "resume",
            "-m",
            "gpt-5.3-codex",
            codex_sid_a,
            "--",
            "turn 1 codex",
        ])
        .output()
        .unwrap();
    assert!(
        c_out1.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&c_out1.stderr)
    );
    let c_ev1: serde_json::Value = serde_json::from_slice(&c_out1.stdout).unwrap();
    assert_eq!(c_ev1["thread_id"], codex_sid_a);
    let c_cap1 = fs::read_to_string(&codex_argv_log).unwrap();
    assert!(!c_cap1.contains("ARG=resume\n"));
    assert!(c_cap1.contains("ARG=-m\nARG=gpt-5.3-codex\n"));
    assert!(c_cap1.contains("CODEX_A_CONTEXT_MARKER"));
    assert!(c_cap1.contains("turn 1 codex"));

    // Turn 2: steady-state on B replaces `<id>` in place while keeping `-m gpt-5.3-codex` & `-- turn 2 codex`.
    let c_out2 = clean_shim_cmd(bin, &os_home, &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "opt2-codex")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "codex",
            "--",
            "exec",
            "--json",
            "resume",
            "-m",
            "gpt-5.3-codex",
            codex_sid_a,
            "--",
            "turn 2 codex",
        ])
        .output()
        .unwrap();
    assert!(c_out2.status.success());
    let c_ev2: serde_json::Value = serde_json::from_slice(&c_out2.stdout).unwrap();
    assert_eq!(c_ev2["thread_id"], codex_sid_a);
    let c_cap2 = fs::read_to_string(&codex_argv_log).unwrap();
    assert!(
        c_cap2.contains(
            "ARG=exec\nARG=--json\nARG=resume\nARG=-m\nARG=gpt-5.3-codex\nARG=codex-b-real-002\nARG=--\nARG=turn 2 codex\n"
        ),
        "Turn 2 Codex args must preserve -m gpt-5.3-codex and replace only session ID: {c_cap2}"
    );

    // 2. Delete S_b on profile B (while stale S_a still exists on A): MUST fail closed (exit 2)
    //    for both same-account B resume AND chained B->C rollover — NEVER resurrect stale A!
    fs::remove_file(codex_b.join("sessions/2026/12/08/rollout-2026-12-08-codex-b-real-002.jsonl"))
        .unwrap();
    let del_b = clean_shim_cmd(bin, &os_home, &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "opt2-codex")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "codex",
            "--",
            "exec",
            "--json",
            "resume",
            codex_sid_a,
            "--",
            "must fail closed",
        ])
        .output()
        .unwrap();
    assert_eq!(
        del_b.status.code(),
        Some(2),
        "deleted S_b on B must fail closed rather than resurrecting stale A"
    );

    set_maestro_agent_route(
        &data,
        &os_home,
        "opt2-codex",
        ShimTool::Codex,
        ToolDefault {
            account_key: "private:codex:codex-flag-c".into(),
            label: "Codex C".into(),
            env_home: codex_c.clone(),
            config_root: codex_c.clone(),
            set_at_ms: now + 50,
        },
        true,
        now + 50,
    )
    .unwrap();
    let del_bc = clean_shim_cmd(bin, &os_home, &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "opt2-codex")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "codex",
            "--",
            "exec",
            "--json",
            "resume",
            codex_sid_a,
            "--",
            "must fail closed on chain",
        ])
        .output()
        .unwrap();
    assert_eq!(
        del_bc.status.code(),
        Some(2),
        "chained B->C with deleted S_b must fail closed"
    );

    fs::remove_dir_all(&codex_b).unwrap();
    let del_prof_b = clean_shim_cmd(bin, &os_home, &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "opt2-codex")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "codex",
            "--",
            "exec",
            "--json",
            "resume",
            codex_sid_a,
            "--",
            "must fail closed with deleted profile B",
        ])
        .output()
        .unwrap();
    assert_eq!(
        del_prof_b.status.code(),
        Some(2),
        "deleted profile B must fail closed rather than resurrecting stale A"
    );

    // 3. Broken stdout pipe (EPIPE) in Option 2 proxy: child ignores SIGPIPE and sleeps,
    //    parent closes stdout after line 1; proxy MUST terminate child and exit promptly (<5s).
    let cl_a = data.join("profiles/epipe-cl-a");
    let cl_b = data.join("profiles/epipe-cl-b");
    fs::create_dir_all(cl_a.join("sessions")).unwrap();
    fs::create_dir_all(cl_b.join("sessions")).unwrap();
    let cl_sid_a = "claude-epipe-a";
    fs::write(
        cl_a.join("sessions").join(format!("{cl_sid_a}.json")),
        b"{}",
    )
    .unwrap();

    let epipe_pid_file = root.join("epipe-child.pid");
    make_exec(
        &real_bin.join("claude"),
        &format!(
            r#"#!/bin/sh
trap '' PIPE
echo "$$" > '{}'
printf '{{"type":"system","session_id":"claude-epipe-b-new"}}\n'
i=0
while [ "$i" -lt 200 ]; do
  printf '{{"type":"progress","session_id":"claude-epipe-b-new","n":%d}}\n' "$i"
  sleep 0.02
  i=$((i + 1))
done
exec sleep 30
"#,
            epipe_pid_file.display()
        ),
    );
    set_maestro_agent_route(
        &data,
        &os_home,
        "epipe-claude",
        ShimTool::Claude,
        ToolDefault {
            account_key: "private:claude:epipe-cl-b".into(),
            label: "Claude EPIPE B".into(),
            env_home: cl_b.clone(),
            config_root: cl_b.clone(),
            set_at_ms: now + 100,
        },
        true,
        now + 100,
    )
    .unwrap();

    let mut proxy = clean_shim_cmd(bin, &os_home, &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "epipe-claude")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "claude",
            "--",
            "--print",
            "--output-format",
            "stream-json",
            "--resume",
            cl_sid_a,
            "--",
            "stream until closed",
        ])
        .spawn()
        .unwrap();

    let stdout_pipe = proxy.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout_pipe);
    let mut first_line = String::new();
    reader.read_line(&mut first_line).unwrap();
    let first_json: serde_json::Value = serde_json::from_str(&first_line).unwrap();
    assert_eq!(first_json["session_id"], cl_sid_a);

    // Close the read end of the pipe (simulating Maestro closing stdout).
    drop(reader);

    let start_wait = std::time::Instant::now();
    let _status = proxy.wait().unwrap();
    assert!(
        start_wait.elapsed() < std::time::Duration::from_secs(5),
        "Option 2 proxy must terminate child promptly on EPIPE without hanging"
    );
    let child_pid: u32 = fs::read_to_string(&epipe_pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(
        !is_pid_alive(child_pid),
        "child PID {child_pid} must be terminated on EPIPE"
    );
}

#[test]
fn maestro_cli_discovery_failure_and_symlink_cli_mark_fallback_sessions_busy_fail_closed() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let home = root.join("home");
    let data = root.join("data");
    let maestro = root.join("maestro");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&maestro).unwrap();
    let now = trogdor::now_ms();

    // Saved maestro-sessions.json claims the agent is "idle" — if CLI discovery fails,
    // F-28 requires falling back for visibility while forcing busy=true (session_state_unconfirmed)
    // and emitting a sanitized warning so auto-switching stays fail-closed.
    fs::write(
        maestro.join("maestro-sessions.json"),
        serde_json::to_vec_pretty(&json!({
            "sessions": [
                {
                    "id": "agent-saved-idle",
                    "name": "Saved-Idle-Agent",
                    "toolType": "claude-code",
                    "cwd": "/tmp/saved",
                    "state": "idle",
                    "bookmarked": false
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let failing_cli = root.join("failing-maestro-cli");
    make_exec(
        &failing_cli,
        "#!/bin/sh\necho 'IPC socket refused' >&2\nexit 1\n",
    );

    let snap_err = collect_maestro_fleet_with_cli(
        &home,
        &data,
        &maestro,
        Some(&failing_cli),
        &ActiveDefaults::empty(now),
        now,
    );
    assert!(!snap_err.maestro_running);
    assert_eq!(snap_err.agents.len(), 1);
    assert_eq!(snap_err.agents[0].id, "agent-saved-idle");
    assert!(
        snap_err.agents[0].busy,
        "CLI discovery failure must keep session_state_unconfirmed=true so fallback idle agents fail closed as busy"
    );
    assert!(
        snap_err
            .warnings
            .iter()
            .any(|w| w.contains("marking agents busy fail-closed")),
        "expected fail-closed warning in fleet.warnings, got: {:?}",
        snap_err.warnings
    );

    // Symlinked cli_path must ALSO be rejected by build_maestro_cli_command (F-61) and fail closed (F-28).
    let valid_cli = root.join("valid-maestro-cli");
    make_exec(
        &valid_cli,
        r#"#!/bin/sh
if [ "$1" = "list" ]; then
  printf '[{"id":"agent-saved-idle","name":"Saved-Idle-Agent","toolType":"claude-code","cwd":"/tmp/saved"}]\n'
  exit 0
fi
printf '{"success":true,"sessions":[{"agentId":"agent-saved-idle","state":"idle"}]}\n'
"#,
    );
    let symlink_cli = root.join("symlink-maestro-cli");
    symlink(&valid_cli, &symlink_cli).unwrap();

    let snap_link = collect_maestro_fleet_with_cli(
        &home,
        &data,
        &maestro,
        Some(&symlink_cli),
        &ActiveDefaults::empty(now),
        now,
    );
    assert!(!snap_link.maestro_running);
    assert_eq!(snap_link.agents.len(), 1);
    assert!(snap_link.agents[0].busy);
    assert!(
        snap_link
            .warnings
            .iter()
            .any(|w| w.contains("symbolic link") && w.contains("marking agents busy fail-closed")),
        "expected symlink rejection warning, got: {:?}",
        snap_link.warnings
    );
}

#[test]
fn manual_system_default_clears_auto_switched_maestro_routes_but_preserves_manual_pins_and_opt_outs()
 {
    use std::os::unix::fs::symlink;
    use trogdor::shim::{
        clear_auto_maestro_routes_for_tool, set_default_reconciling_maestro_routes,
    };

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let data = root.join("data");
    let maestro_dir = root.join("maestro");
    let real_bin = root.join("real-bin");
    let codex_old = data.join("profiles/codex-old");
    let codex_fyc = data.join("profiles/codex-fyc-200");
    let claude_a = data.join("profiles/claude-a");
    fs::create_dir_all(&codex_old).unwrap();
    fs::create_dir_all(&codex_fyc).unwrap();
    fs::create_dir_all(&claude_a).unwrap();
    fs::create_dir_all(&maestro_dir).unwrap();
    fs::create_dir_all(&real_bin).unwrap();

    make_exec(
        &real_bin.join("codex"),
        r#"#!/bin/sh
printf '{"codex_home":"%s","account":"%s"}\n' "$CODEX_HOME" "$TROGDOR_SHIM_ACCOUNT"
"#,
    );

    let os_home = os_home_dir().expect("os home dir");
    let now = 1_798_188_900_000i64;

    // 1. Seed a legacy pre-flag auto-switched Codex route (omitting `manual_pin`, matching live disk files).
    fs::write(
        maestro_agent_routes_path(&data),
        serde_json::to_vec_pretty(&json!({
            "version": 1,
            "updated_at_ms": now - 5_000,
            "agents": {
                "agent-legacy-auto": {
                    "agent_id": "agent-legacy-auto",
                    "tool": "codex",
                    "target": {
                        "account_key": "private:codex:codex-old",
                        "label": "Codex Old",
                        "env_home": codex_old,
                        "config_root": codex_old,
                        "set_at_ms": now - 5_000
                    },
                    "auto_switch": true,
                    "updated_at_ms": now - 5_000
                }
            },
            "auto_switch_opt_out": []
        }))
        .unwrap(),
    )
    .unwrap();

    // 2. Add a new auto-switched Codex route via execute_maestro_agent_switch_with_cli (auto_triggered: true).
    let outcome_auto = execute_maestro_agent_switch_with_cli(
        &os_home,
        &data,
        &maestro_dir,
        None,
        &PendingMaestroSwitch {
            agent_id: "agent-new-auto".into(),
            agent_name: "New Auto Agent".into(),
            from_tool: ShimTool::Codex,
            from_account_label: "Codex FYC".into(),
            kind: PendingMaestroSwitchKind::SameProviderAccount {
                target: ToolDefault {
                    account_key: "private:codex:codex-old".into(),
                    label: "Codex Old".into(),
                    env_home: codex_old.clone(),
                    config_root: codex_old.clone(),
                    set_at_ms: now - 4_000,
                },
            },
            reason: "Auto-switch: reached 95%".into(),
            queued_at_ms: now - 4_000,
            auto_triggered: true,
        },
        false,
        now - 4_000,
    )
    .unwrap();
    assert!(matches!(outcome_auto, MaestroSwitchOutcome::Applied { .. }));

    // 3. Add a manually pinned Codex route (auto_triggered: false) and an opted-out Codex route.
    let outcome_manual = execute_maestro_agent_switch_with_cli(
        &os_home,
        &data,
        &maestro_dir,
        None,
        &PendingMaestroSwitch {
            agent_id: "agent-manual-pin".into(),
            agent_name: "Manual Pin Agent".into(),
            from_tool: ShimTool::Codex,
            from_account_label: "Codex FYC".into(),
            kind: PendingMaestroSwitchKind::SameProviderAccount {
                target: ToolDefault {
                    account_key: "private:codex:codex-old".into(),
                    label: "Codex Old".into(),
                    env_home: codex_old.clone(),
                    config_root: codex_old.clone(),
                    set_at_ms: now - 3_000,
                },
            },
            reason: "Manual switch".into(),
            queued_at_ms: now - 3_000,
            auto_triggered: false,
        },
        false,
        now - 3_000,
    )
    .unwrap();
    assert!(matches!(
        outcome_manual,
        MaestroSwitchOutcome::Applied { .. }
    ));

    // Opt-out route (`auto_switch: false`) + another provider's auto-switched route (Claude).
    set_maestro_agent_route(
        &data,
        &os_home,
        "agent-opt-out",
        ShimTool::Codex,
        ToolDefault {
            account_key: "private:codex:codex-old".into(),
            label: "Codex Old".into(),
            env_home: codex_old.clone(),
            config_root: codex_old.clone(),
            set_at_ms: now - 2_000,
        },
        false,
        now - 2_000,
    )
    .unwrap();
    let _ = execute_maestro_agent_switch_with_cli(
        &os_home,
        &data,
        &maestro_dir,
        None,
        &PendingMaestroSwitch {
            agent_id: "agent-claude-auto".into(),
            agent_name: "Claude Auto Agent".into(),
            from_tool: ShimTool::Claude,
            from_account_label: "Claude Other".into(),
            kind: PendingMaestroSwitchKind::SameProviderAccount {
                target: ToolDefault {
                    account_key: "private:claude:claude-a".into(),
                    label: "Claude A".into(),
                    env_home: claude_a.clone(),
                    config_root: claude_a.clone(),
                    set_at_ms: now - 1_000,
                },
            },
            reason: "Auto-switch".into(),
            queued_at_ms: now - 1_000,
            auto_triggered: true,
        },
        false,
        now - 1_000,
    )
    .unwrap();

    // 4. User manually sets codex-fyc-200 as system default.
    let change = set_default_reconciling_maestro_routes(
        &data,
        &os_home,
        ShimTool::Codex,
        ToolDefault {
            account_key: "private:codex:codex-fyc-200".into(),
            label: "codex-fyc-200".into(),
            env_home: codex_fyc.clone(),
            config_root: codex_fyc.clone(),
            set_at_ms: now,
        },
        None,
        now,
    )
    .unwrap();
    assert_eq!(change.maestro_auto_routes_cleared, 2);
    assert_eq!(change.maestro_pinned_routes_remaining, 2);

    let routes_after = read_maestro_agent_routes(&data).unwrap().unwrap();
    assert!(!routes_after.agents.contains_key("agent-legacy-auto"));
    assert!(!routes_after.agents.contains_key("agent-new-auto"));
    assert!(routes_after.agents["agent-manual-pin"].manual_pin);
    assert!(!routes_after.agents["agent-opt-out"].auto_switch);
    assert!(routes_after.agents.contains_key("agent-claude-auto"));

    // 5. Verify actual shim invocation routes formerly auto-switched Codex agents to codex-fyc-200,
    //    while manually pinned Codex agents keep their explicit pin.
    let bin = env!("CARGO_BIN_EXE_trogdor");
    let test_path = format!("{}:/usr/bin:/bin", real_bin.display());
    for (agent_id, expected_home, expected_key) in [
        (
            "agent-legacy-auto",
            &codex_fyc,
            "private:codex:codex-fyc-200",
        ),
        ("agent-new-auto", &codex_fyc, "private:codex:codex-fyc-200"),
        ("agent-manual-pin", &codex_old, "private:codex:codex-old"),
        ("agent-opt-out", &codex_old, "private:codex:codex-old"),
    ] {
        let out = Command::new(bin)
            .env("HOME", &os_home)
            .env("PATH", &test_path)
            .env("MAESTRO_CALLER_AGENT_ID", agent_id)
            .env_remove("CODEX_HOME")
            .env_remove("TROGDOR_BYPASS_SHIM")
            .env_remove("TROGDOR_SHIM_BYPASS")
            .env_remove("TROGDOR_SHIM_PINNED_TOOL")
            .env_remove("TROGDOR_SHIM_DEPTH")
            .args(["--data-dir", data.to_str().unwrap(), "shim", "codex", "--"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            parsed["codex_home"],
            expected_home.to_str().unwrap(),
            "agent={agent_id}"
        );
        assert_eq!(parsed["account"], expected_key, "agent={agent_id}");
    }

    // 6. Adversarial: symlinked maestro-agent-routes.json must fail closed without touching target.
    let sym_data = root.join("sym-data");
    fs::create_dir_all(&sym_data).unwrap();
    let victim = root.join("victim.json");
    fs::write(&victim, b"sentinel").unwrap();
    symlink(&victim, maestro_agent_routes_path(&sym_data)).unwrap();
    assert!(clear_auto_maestro_routes_for_tool(&sym_data, Some(ShimTool::Codex), now).is_err());
    assert_eq!(fs::read(&victim).unwrap(), b"sentinel");
}

#[test]
fn maestro_batch_and_synopsis_turns_inherit_parent_route_and_resume_limit_paused_auto_runs() {
    use trogdor::{
        maestro::resume_limit_paused_auto_runs_for_tool_with_cli, shim::maestro_parent_agent_id,
    };

    assert_eq!(
        maestro_parent_agent_id("a9e57aab-1d6f-4652-ad0e-5e33c60af435-batch-1798188805416"),
        Some("a9e57aab-1d6f-4652-ad0e-5e33c60af435")
    );
    assert_eq!(
        maestro_parent_agent_id("a9e57aab-1d6f-4652-ad0e-5e33c60af435-synopsis-1798188805416"),
        Some("a9e57aab-1d6f-4652-ad0e-5e33c60af435")
    );
    for bad in [
        "../escape-batch-123",
        "agent-batch-abc",
        "agent-batch-",
        "agent-batch-123456789012345678901",
        "plain-agent",
    ] {
        assert_eq!(
            maestro_parent_agent_id(bad),
            None,
            "unexpected match for {bad:?}"
        );
    }

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let data = root.join("data");
    let real_bin = root.join("real-bin");
    let codex_default = data.join("profiles/codex-default");
    let codex_pinned = data.join("profiles/codex-pinned");
    fs::create_dir_all(&codex_default).unwrap();
    fs::create_dir_all(&codex_pinned).unwrap();
    fs::create_dir_all(&real_bin).unwrap();

    make_exec(
        &real_bin.join("codex"),
        r#"#!/bin/sh
printf '{"codex_home":"%s","account":"%s"}\n' "$CODEX_HOME" "$TROGDOR_SHIM_ACCOUNT"
"#,
    );

    let os_home = os_home_dir().expect("os home dir");
    let now = 1_798_189_000_000i64;
    set_default(
        &data,
        &os_home,
        ShimTool::Codex,
        ToolDefault {
            account_key: "private:codex:default".into(),
            label: "Codex Default".into(),
            env_home: codex_default.clone(),
            config_root: codex_default.clone(),
            set_at_ms: now,
        },
        None,
        now,
    )
    .unwrap();
    set_maestro_agent_route(
        &data,
        &os_home,
        "agent-codex-pinned",
        ShimTool::Codex,
        ToolDefault {
            account_key: "private:codex:pinned".into(),
            label: "Codex Pinned".into(),
            env_home: codex_pinned.clone(),
            config_root: codex_pinned.clone(),
            set_at_ms: now,
        },
        true,
        now,
    )
    .unwrap();

    let bin = env!("CARGO_BIN_EXE_trogdor");
    let test_path = format!("{}:/usr/bin:/bin", real_bin.display());
    for synthetic_id in [
        "agent-codex-pinned-batch-1798188805416",
        "agent-codex-pinned-synopsis-1798188805416",
    ] {
        let out = Command::new(bin)
            .env("HOME", &os_home)
            .env("PATH", &test_path)
            .env("MAESTRO_CALLER_AGENT_ID", synthetic_id)
            .env_remove("CODEX_HOME")
            .env_remove("TROGDOR_BYPASS_SHIM")
            .env_remove("TROGDOR_SHIM_BYPASS")
            .env_remove("TROGDOR_SHIM_PINNED_TOOL")
            .env_remove("TROGDOR_SHIM_DEPTH")
            .args(["--data-dir", data.to_str().unwrap(), "shim", "codex", "--"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(parsed["codex_home"], codex_pinned.to_str().unwrap());
        assert_eq!(parsed["account"], "private:codex:pinned");
    }

    // Test limit-paused Auto Run resumption after default flip:
    // - `agent-unpinned` had a recent `-batch-` turn and is limit-paused -> resumed!
    // - `agent-codex-pinned` is still manually pinned -> NOT probed/resumed!
    // - `agent-auth-err` is paused on an auth error (non-limit) -> NOT resumed!
    for (aid, src) in [
        ("agent-unpinned-batch-1798188805416", Some("auto")),
        ("agent-codex-pinned-batch-1798188805417", Some("auto")),
        ("agent-auth-err-batch-1798188805418", Some("auto")),
    ] {
        record_maestro_turn(
            &data,
            &MaestroTurnRecord {
                agent_id: aid.into(),
                tab_id: None,
                query_source: src.map(str::to_string),
                tool: ShimTool::Codex,
                account_key: Some("private:codex:default".into()),
                account_label: Some("Codex Default".into()),
                config_root: Some(codex_default.clone()),
                pid: dead_pid(),
                turn_started_at_ms: now - 30_000,
                turn_count: 1,
            },
        )
        .unwrap();
    }

    let log_file = root.join("resume-cli.log");
    let fake_cli = root.join("fake-maestro-cli");
    make_exec(
        &fake_cli,
        &format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> '{}'
if [ "$1" = "auto-run-status" ]; then
  if [ "$3" = "agent-auth-err" ]; then
    printf '{{"success":true,"state":{{"isRunning":true,"isStopping":false,"errorPaused":true,"errorMessage":"Unauthorized API key"}}}}\n'
  else
    printf '{{"success":true,"state":{{"isRunning":true,"isStopping":false,"errorPaused":true,"errorMessage":"Usage limit reached. Please wait or check your plan quota."}}}}\n'
  fi
  exit 0
fi
if [ "$1" = "resume-auto-run" ]; then
  printf '{{"success":true}}\n'
  exit 0
fi
exit 1
"#,
            log_file.display()
        ),
    );

    let resumed = resume_limit_paused_auto_runs_for_tool_with_cli(
        &data,
        Some(&fake_cli),
        ShimTool::Codex,
        now,
    );
    assert_eq!(resumed, 1);
    let logged = fs::read_to_string(&log_file).unwrap();
    assert!(
        logged.contains("resume-auto-run -a agent-unpinned --json"),
        "{logged}"
    );
    assert!(
        !logged.contains("agent-codex-pinned"),
        "manually pinned agent must not be touched: {logged}"
    );
    assert!(
        !logged.contains("resume-auto-run -a agent-auth-err"),
        "non-limit auth error must never auto-resume: {logged}"
    );
}

#[test]
fn codex_session_rollover_finds_uuidv7_session_beyond_1024_entries_and_rejects_symlinks() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let data = root.join("data");
    let real_bin = root.join("real-bin");
    let codex_old = data.join("profiles/codex-old");
    let codex_new = data.join("profiles/codex-new");
    fs::create_dir_all(codex_old.join("sessions/2026/03/01")).unwrap();
    fs::create_dir_all(codex_old.join("sessions/2026/12/25")).unwrap();
    fs::create_dir_all(&codex_new).unwrap();
    fs::create_dir_all(&real_bin).unwrap();

    // Populate >1,024 older dummy files to guarantee the old 1024-entry cap would have missed Dec 25.
    for i in 0..1_200 {
        let p = codex_old
            .join("sessions/2026/03/01")
            .join(format!("rollout-2026-03-01T00-00-00-dummy-{i:04}.jsonl"));
        fs::write(&p, b"{}\n").unwrap();
    }

    // Synthetic UUIDv7 session on 2026-12-25 (`01a2ac69-a858-7e72-b384-00000000cafe`) so it never collides with host ~/.codex.
    let uuidv7_id = "01a2ac69-a858-7e72-b384-00000000cafe";
    let transcript = codex_old
        .join("sessions/2026/12/25")
        .join(format!("rollout-2026-12-25T08-55-35-{uuidv7_id}.jsonl"));
    fs::write(
        &transcript,
        concat!(
            r#"{"type":"session_meta","payload":{"id":"01a2ac69-a858-7e72-b384-00000000cafe","cwd":"/tmp/demo"}}"#,
            "\n",
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Please audit the codex rollover"}]}}"#,
            "\n",
            r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Audited codex rollover path."}]}}"#,
            "\n"
        ),
    )
    .unwrap();

    // Also place a hostile symlink in the same date dir for another synthetic UUIDv7 ID.
    let secret_outside = root.join("secret-outside.jsonl");
    fs::write(&secret_outside, b"TOP_SECRET_SHOULD_NOT_BE_READ\n").unwrap();
    let symlink_id = "01a2ac69-a859-7e72-b384-00000000beef";
    symlink(
        &secret_outside,
        codex_old
            .join("sessions/2026/12/25")
            .join(format!("rollout-2026-12-25T08-55-36-{symlink_id}.jsonl")),
    )
    .unwrap();

    let args_dump = root.join("codex-args.txt");
    let env_dump = root.join("codex-env.txt");
    make_exec(
        &real_bin.join("codex"),
        &format!(
            r#"#!/bin/sh
printf '%s' "$CODEX_HOME" > '{}'
printf '%s' "$*" > '{}'
printf '{{"type":"thread.started","thread_id":"01a2ac70-0000-7000-8000-000000000001"}}\n'
"#,
            env_dump.display(),
            args_dump.display()
        ),
    );

    let os_home = os_home_dir().expect("os home dir");
    let now = 1_798_189_100_000i64;
    set_default(
        &data,
        &os_home,
        ShimTool::Codex,
        ToolDefault {
            account_key: "private:codex:codex-new".into(),
            label: "codex-fyc-200".into(),
            env_home: codex_new.clone(),
            config_root: codex_new.clone(),
            set_at_ms: now,
        },
        None,
        now,
    )
    .unwrap();

    let bin = env!("CARGO_BIN_EXE_trogdor");
    let test_path = format!("{}:/usr/bin:/bin", real_bin.display());
    let out = Command::new(bin)
        .env("HOME", &os_home)
        .env("PATH", &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "agent-big-archive")
        .env("MAESTRO_SESSION_ROLLOVER", "1")
        .env_remove("CODEX_HOME")
        .env_remove("TROGDOR_BYPASS_SHIM")
        .env_remove("TROGDOR_SHIM_BYPASS")
        .env_remove("TROGDOR_SHIM_PINNED_TOOL")
        .env_remove("TROGDOR_SHIM_DEPTH")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "codex",
            "--",
            "exec",
            "--json",
            "resume",
            uuidv7_id,
            "continue work",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert!(
        lines.len() >= 2,
        "expected rollover control frame + codex output, got: {stdout}"
    );
    let control: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(control["type"], "maestro_session_rollover");
    assert_eq!(control["previous_session_id"], uuidv7_id);
    assert_eq!(control["to_account"], "codex-fyc-200");
    assert_eq!(
        fs::read_to_string(&env_dump).unwrap(),
        codex_new.to_str().unwrap()
    );
    let args_str = fs::read_to_string(&args_dump).unwrap();
    assert!(
        !args_str.contains("resume "),
        "resume must be stripped on rollover: {args_str}"
    );
    assert!(
        args_str.contains("Trogdor automatic account rollover"),
        "{args_str}"
    );
    assert!(
        args_str.contains("Audited codex rollover path"),
        "{args_str}"
    );

    // Symlinked transcript in source profile must NEVER trigger rollover or read the symlink target.
    let _ = fs::remove_file(&args_dump);
    let out_sym = Command::new(bin)
        .env("HOME", &os_home)
        .env("PATH", &test_path)
        .env("MAESTRO_CALLER_AGENT_ID", "agent-big-archive")
        .env("MAESTRO_SESSION_ROLLOVER", "1")
        .env_remove("CODEX_HOME")
        .env_remove("TROGDOR_BYPASS_SHIM")
        .env_remove("TROGDOR_SHIM_BYPASS")
        .env_remove("TROGDOR_SHIM_PINNED_TOOL")
        .env_remove("TROGDOR_SHIM_DEPTH")
        .args([
            "--data-dir",
            data.to_str().unwrap(),
            "shim",
            "codex",
            "--",
            "exec",
            "--json",
            "resume",
            symlink_id,
            "continue work",
        ])
        .output()
        .unwrap();
    assert!(out_sym.status.success());
    let sym_stdout = String::from_utf8_lossy(&out_sym.stdout);
    let sym_args = fs::read_to_string(&args_dump).unwrap();
    assert!(!sym_stdout.contains("TOP_SECRET_SHOULD_NOT_BE_READ"));
    assert!(!sym_args.contains("TOP_SECRET_SHOULD_NOT_BE_READ"));
    assert!(!sym_stdout.contains("maestro_session_rollover"));
}
