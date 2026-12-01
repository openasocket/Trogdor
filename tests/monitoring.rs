use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
};
use trogdor::{
    analytics::{DAY, MINUTE, Metrics, Sample, Tokens},
    crew::{Locations, Observer},
    now_ms, service,
    store::Store,
    usage::{Scanner, Source},
};
fn temp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}
fn write(p: &Path, s: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, s).unwrap();
}
fn iso(t: i64) -> String {
    chrono::DateTime::from_timestamp_millis(t)
        .unwrap()
        .to_rfc3339()
}
fn codex(t: i64, n: u64) -> String {
    format!(
        "{}\n",
        json!({"timestamp":iso(t),"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":n,"output_tokens":20,"cached_input_tokens":n/2,"reasoning_output_tokens":5}}}})
    )
}

#[test]
fn scheduled_scans_keep_fast_and_slow_providers_independent_without_refreshing_cached_age() {
    use trogdor::refresh::{Rate, Settings};
    let t = temp();
    let now = now_ms();
    let codex_dir = t.path().join("codex");
    let claude_dir = t.path().join("claude");
    let c = codex_dir.join("one.jsonl");
    let a = claude_dir.join("one.jsonl");
    let claude = |id: &str, n: u64| {
        format!(
            "{}\n",
            json!({"timestamp":iso(now),"message":{"id":id,"model":"claude-opus","usage":{"input_tokens":n,"output_tokens":20}}})
        )
    };
    write(&c, &codex(now, 100));
    write(&a, &claude("one", 100));
    let sources = vec![
        Source {
            root: codex_dir.clone(),
            harness: "codex".into(),
            accounts: vec!["codex:one".into()],
        },
        Source {
            root: claude_dir,
            harness: "claude".into(),
            accounts: vec!["claude:one".into()],
        },
    ];
    let mut settings = Settings::default();
    settings.0.insert(
        "codex".into(),
        Rate {
            usage_secs: 1,
            quota_secs: 45,
        },
    );
    settings.0.insert(
        "claude".into(),
        Rate {
            usage_secs: 60,
            quota_secs: 300,
        },
    );
    let mut scanner = Scanner::default();
    let tokens = |scan: &trogdor::usage::Scan, h: &str| {
        scan.samples
            .iter()
            .filter(|(p, _, _)| p == h)
            .map(|(_, _, s)| s.tokens.total())
            .sum::<u64>()
    };
    let first = scanner
        .scan_scheduled(&sources, now, &settings, false)
        .unwrap();
    assert_eq!(tokens(&first, "claude"), 120);
    write(&c, &(codex(now, 100) + &codex(now + 1000, 200)));
    write(&codex_dir.join("new.jsonl"), &codex(now + 1000, 5));
    write(&a, &(claude("one", 100) + &claude("two", 200)));
    let fast = scanner
        .scan_scheduled(&sources, now + 1000, &settings, false)
        .unwrap();
    assert_eq!(tokens(&fast, "codex"), 245);
    assert_eq!(tokens(&fast, "claude"), 120);
    assert_eq!(fast.refreshed_at["claude"], now);
    assert_eq!(fast.refreshed_at["codex"], now + 1000);
    settings.0.get_mut("codex").unwrap().usage_secs = 300;
    let slower = scanner
        .scan_scheduled(&sources, now + 2000, &settings, false)
        .unwrap();
    assert_eq!(slower.bytes_read, 0);
    assert_eq!(slower.refreshed_at["codex"], now + 1000);
    settings.0.get_mut("claude").unwrap().usage_secs = 1;
    let changed = scanner
        .scan_scheduled(&sources, now + 2000, &settings, false)
        .unwrap();
    assert_eq!(tokens(&changed, "claude"), 340);
    assert_eq!(changed.refreshed_at["codex"], now + 1000);
    let forced = scanner
        .scan_scheduled(&sources, now + 3000, &settings, true)
        .unwrap();
    assert_eq!(forced.refreshed_at["codex"], now + 3000);
    let removed = scanner
        .scan_scheduled(&sources[..1], now + 4000, &settings, false)
        .unwrap();
    assert_eq!(tokens(&removed, "claude"), 0);
}

#[test]
fn fast_provider_growth_cannot_overrun_the_shared_sample_budget_with_slow_cached_history() {
    use trogdor::refresh::{Rate, Settings};
    let t = temp();
    let now = now_ms();
    let slow = t.path().join("codex");
    let fast = t.path().join("claude");
    let history: String = (1..=12_000).map(|n| codex(now, n)).collect();
    for i in 0..8 {
        let path = slow.join(format!("{i}.jsonl"));
        write(&path, &history);
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60))
            .unwrap();
    }
    let rows = |count: usize| -> String {
        (0..count)
            .map(|i| {
                format!(
                    "{}\n",
                    json!({"timestamp":iso(now),"message":{"id":format!("m{i}"),"usage":{"input_tokens":1}}})
                )
            })
            .collect()
    };
    let path = fast.join("live.jsonl");
    write(&path, &rows(4000));
    let sources = vec![
        Source {
            root: fast,
            harness: "claude".into(),
            accounts: vec!["claude:one".into()],
        },
        Source {
            root: slow,
            harness: "codex".into(),
            accounts: vec!["codex:one".into()],
        },
    ];
    let mut settings = Settings::default();
    settings.0.insert(
        "claude".into(),
        Rate {
            usage_secs: 1,
            quota_secs: 45,
        },
    );
    settings.0.insert(
        "codex".into(),
        Rate {
            usage_secs: 3600,
            quota_secs: 45,
        },
    );
    let mut scanner = Scanner::default();
    let initial = scanner
        .scan_scheduled(&sources, now, &settings, false)
        .unwrap();
    assert_eq!(initial.samples.len(), 100_000);
    assert!(initial.partial.is_empty());
    write(&path, &rows(5000));
    let next = scanner
        .scan_scheduled(&sources, now + 1000, &settings, false)
        .unwrap();
    assert_eq!(next.samples.len(), 100_000);
    assert_eq!(
        next.samples
            .iter()
            .filter(|(p, _, _)| p == "claude")
            .count(),
        5000
    );
    assert!(next.partial.contains("codex"));
    assert_eq!(next.refreshed_at["codex"], now);
    assert!(next.bytes_read < 200_000);
}
fn registry(root: &Path) -> rusqlite::Connection {
    fs::create_dir_all(root).unwrap();
    let c = rusqlite::Connection::open(root.join("ledger.db")).unwrap();
    c.execute_batch("CREATE TABLE account_profiles(profile_id TEXT PRIMARY KEY,harness_type TEXT,slot_label TEXT,health_status TEXT,routing_strategy TEXT,quota_used_pct REAL,reset_at_ms INTEGER,total_tokens_consumed INTEGER,consumption_velocity_per_min REAL,est_api_value_usd REAL,total_vv_produced REAL,updated_at_ms INTEGER);").unwrap();
    c
}
fn add(c: &rusqlite::Connection, id: &str, h: &str) {
    c.execute("INSERT INTO account_profiles VALUES(?1,?2,?1,'healthy','fill_then_switch',40,NULL,500,10,1.2,2,?3)",rusqlite::params![id,h,now_ms()]).unwrap();
}
fn loc(t: &tempfile::TempDir) -> Locations {
    // GitHub's macOS runner reports temp dirs through /var, a symlink to
    // /private/var. Ledger reads reject any ancestor link.
    let root = t.path().canonicalize().unwrap();
    Locations::new(root.join("home"), root.join("crew"))
}
#[test]
fn rolling_windows_decay_and_cache_is_not_double_counted() {
    let now = now_ms();
    let s = Sample {
        at: now - 30_000,
        model: "gpt-5-codex".into(),
        session: "one".into(),
        tokens: Tokens {
            input: 50,
            output: 20,
            cache_read: 50,
            cache_write: 0,
            reasoning: 5,
        },
    };
    let m = Metrics::from_samples([&s].into_iter(), now);
    assert_eq!(m.tokens_1m, 120);
    assert_eq!(m.tokens_24h, 120);
    assert_eq!(m.cache_hit(), Some(50.));
    assert!(m.estimated_api_5h > 0.);
    assert_eq!(m.priced_tokens_7d, 120);
    let quiet = Metrics::from_samples([&s].into_iter(), now + 6 * MINUTE);
    assert_eq!(quiet.tokens_per_second, 0.);
    assert!(quiet.velocity > 0.);
    let decayed = Metrics::from_samples([&s].into_iter(), now + 16 * MINUTE);
    assert_eq!(decayed.velocity, 0.);
    assert_eq!(decayed.tokens_24h, 120);
    assert_eq!(
        Metrics::from_samples([&s].into_iter(), now + 8 * DAY).tokens_7d,
        0
    );
}
#[test]
fn scanner_appends_partial_lines_and_avoids_recounting() {
    let t = temp();
    let now = now_ms();
    let path = t.path().join("one.jsonl");
    let line = codex(now - 1000, 100);
    write(&path, &line[..line.len() / 2]);
    let sources = [Source {
        root: t.path().into(),
        harness: "codex".into(),
        accounts: vec!["codex:one".into()],
    }];
    let mut scanner = Scanner::default();
    assert!(scanner.scan(&sources, now).unwrap().samples.is_empty());
    write(&path, &line);
    let first = scanner.scan(&sources, now).unwrap();
    assert_eq!(first.samples.len(), 1);
    assert_eq!(first.samples[0].2.tokens.total(), 120);
    let second = scanner.scan(&sources, now + 1000).unwrap();
    assert_eq!(second.bytes_read, 0);
    assert_eq!(second.samples.len(), 1);
    let mut raw = line;
    raw.push_str(&codex(now, 200));
    write(&path, &raw);
    let next = scanner.scan(&sources, now + 1000).unwrap();
    assert_eq!(
        next.samples
            .iter()
            .map(|(_, _, s)| s.tokens.total())
            .sum::<u64>(),
        220
    );
}
#[test]
fn oversized_blob_does_not_hide_later_usage() {
    let t = temp();
    let now = now_ms();
    write(
        &t.path().join("one.jsonl"),
        &format!("{}\n{}", "x".repeat(1024 * 1024 + 8), codex(now, 200)),
    );
    let scan = Scanner::default()
        .scan(
            &[Source {
                root: t.path().into(),
                harness: "codex".into(),
                accounts: vec![],
            }],
            now,
        )
        .unwrap();
    assert_eq!(scan.samples.len(), 1);
    assert_eq!(scan.samples[0].2.tokens.total(), 220);
    assert!(scan.partial.contains("codex"));
}
#[test]
fn claude_streaming_max_and_future_records() {
    let t = temp();
    let now = now_ms();
    let mut raw = String::new();
    for n in [2, 40, 4000] {
        raw.push_str(&format!("{}\n",json!({"timestamp":iso(now-1000),"message":{"id":"one","model":"claude-sonnet-4-5","usage":{"input_tokens":10,"output_tokens":n,"cache_read_input_tokens":20,"cache_creation_input_tokens":5}}})));
    }
    raw.push_str(&format!("{}\n",json!({"timestamp":iso(now+60_000),"message":{"id":"future","usage":{"output_tokens":99999}}})));
    write(&t.path().join("one.jsonl"), &raw);
    let scan = Scanner::default()
        .scan(
            &[Source {
                root: t.path().into(),
                harness: "claude".into(),
                accounts: vec![],
            }],
            now,
        )
        .unwrap();
    assert_eq!(scan.samples.len(), 1);
    assert_eq!(scan.samples[0].2.tokens.total(), 4035);
}
#[test]
fn compatibility_reads_committed_wal_without_touching_source() {
    let t = temp();
    let l = loc(&t);
    fs::create_dir_all(&l.home).unwrap();
    let c = registry(&l.config);
    c.execute_batch("PRAGMA journal_mode=WAL;PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    add(&c, "codex-local", "codex");
    write(
        &l.home.join(".codex/sessions/one.jsonl"),
        &codex(now_ms() - 1000, 100),
    );
    let paths: Vec<PathBuf> = fs::read_dir(&l.config)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    let before: Vec<_> = paths.iter().map(|p| fs::read(p).unwrap()).collect();
    let s = Observer::default().read(&l, now_ms()).unwrap();
    assert_eq!(s.accounts.len(), 1);
    assert_eq!(s.metrics.tokens_24h, 120);
    for (p, b) in paths.iter().zip(before) {
        assert_eq!(fs::read(p).unwrap(), b);
    }
    assert_eq!(fs::read_dir(&l.config).unwrap().count(), paths.len());
}
#[test]
fn malformed_registry_row_does_not_hide_healthy_accounts() {
    let t = temp();
    let l = loc(&t);
    fs::create_dir_all(&l.home).unwrap();
    let c = registry(&l.config);
    add(&c, "codex-local", "codex");
    add(&c, "bad", "claude");
    c.execute(
        "UPDATE account_profiles SET quota_used_pct=900 WHERE profile_id='bad'",
        [],
    )
    .unwrap();
    let s = Observer::default().read(&l, now_ms()).unwrap();
    assert!(s.accounts.iter().any(|a| a.id == "codex-local"));
    assert!(!s.accounts.iter().any(|a| a.id == "bad"));
    assert!(!s.notices.is_empty());
}
#[cfg(unix)]
#[test]
fn shared_usage_is_counted_once_and_never_moves_with_active_alias() {
    use std::os::unix::fs::symlink;
    let t = temp();
    let l = loc(&t);
    let c = registry(&l.config);
    for id in ["first", "second"] {
        add(&c, id, "claude");
        let p = l.home.join(format!(".claude-{id}"));
        fs::create_dir_all(&p).unwrap();
    }
    let shared = l.config.join("shared-state/claude/projects");
    write(
        &shared.join("session.jsonl"),
        &format!(
            "{}\n",
            json!({"timestamp":iso(now_ms()-1000),"message":{"id":"a","usage":{"input_tokens":100,"output_tokens":20}}})
        ),
    );
    for id in ["first", "second"] {
        symlink(&shared, l.home.join(format!(".claude-{id}/projects"))).unwrap();
        write(
            &l.home.join(format!(".claude-{id}/history.jsonl")),
            "{\"sessionId\":\"session\"}\n",
        );
    }
    let mut observer = Observer::default();
    let s = observer.read(&l, now_ms()).unwrap();
    assert_eq!(s.metrics.tokens_24h, 120);
    assert_eq!(
        s.accounts.iter().map(|a| a.metrics.tokens_24h).sum::<u64>(),
        0
    );
    assert_eq!(s.providers[0].unassigned_tokens_24h, 120);
    write(
        &l.config.join("active-accounts/state.json"),
        "{\"claude\":\"second\"}",
    );
    let s = observer.read(&l, now_ms()).unwrap();
    assert_eq!(s.metrics.tokens_24h, 120);
    assert_eq!(
        s.accounts.iter().map(|a| a.metrics.tokens_24h).sum::<u64>(),
        0
    );
}
#[cfg(unix)]
#[test]
fn hostile_alias_and_sidecar_are_rejected_without_reading_escape() {
    use std::os::unix::fs::symlink;
    let t = temp();
    let l = loc(&t);
    let c = registry(&l.config);
    add(&c, "codex-local", "codex");
    let outside = t.path().join("outside");
    write(&outside.join("secret.jsonl"), &codex(now_ms(), 999));
    fs::create_dir_all(l.home.join(".codex")).unwrap();
    symlink(&outside, l.home.join(".codex/sessions")).unwrap();
    let s = Observer::default().read(&l, now_ms()).unwrap();
    assert_eq!(s.metrics.tokens_24h, 0);
    assert_eq!(s.source_files, 0);
    symlink(&outside, l.config.join("ledger.db-journal")).unwrap();
    assert!(Observer::default().read(&l, now_ms()).is_err());
}
#[test]
fn desktop_and_embedded_monitor_have_single_owners() {
    let t = temp();
    let store = Store::open(t.path().join("state")).unwrap();
    let window = service::desktop_lock(&store).unwrap();
    assert!(service::desktop_lock(&store).is_err());
    drop(window);
    assert!(service::desktop_lock(&store).is_ok());
    let monitor = service::Embedded::start(store.clone()).unwrap();
    assert!(service::lock(&store).is_err());
    drop(monitor);
    assert!(service::lock(&store).is_ok());
    assert!(!store.snapshot(now_ms()).unwrap().service_running());
}

#[test]
fn both_registries_survive_and_missing_alias_never_invents_an_active_account() {
    let t = temp();
    let l = loc(&t);
    fs::create_dir_all(&l.home).unwrap();
    let cli = registry(&l.config);
    add(&cli, "first", "codex");
    add(&cli, "shared", "claude");
    let desktop = registry(l.ledgers[1].parent().unwrap());
    add(&desktop, "second", "grok");
    add(&desktop, "shared", "claude");
    desktop.execute("UPDATE account_profiles SET slot_label='newer',updated_at_ms=updated_at_ms+1000 WHERE profile_id='shared'", []).unwrap();
    let s = Observer::default().read(&l, now_ms()).unwrap();
    assert_eq!(s.accounts.len(), 3);
    assert!(s.accounts.iter().all(|a| !a.active));
    assert_eq!(
        s.accounts.iter().find(|a| a.id == "shared").unwrap().label,
        "newer"
    );
    write(
        &l.config.join("active-accounts/state.json"),
        r#"{"codex":"first"}"#,
    );
    let s = Observer::default().read(&l, now_ms()).unwrap();
    assert!(s.accounts.iter().find(|a| a.id == "first").unwrap().active);
}

#[test]
fn native_activity_is_visible_when_only_secondary_slots_are_registered() {
    let t = temp();
    let l = loc(&t);
    let now = now_ms();
    let c = registry(&l.config);
    add(&c, "secondary", "codex");
    write(
        &l.home.join(".codex/sessions/current.jsonl"),
        &codex(now - 1000, 100),
    );
    let s = Observer::default().read(&l, now).unwrap();
    assert_eq!(s.metrics.tokens_24h, 120);
    assert_eq!(s.providers[0].unassigned_tokens_24h, 120);
    assert_eq!(s.accounts[0].metrics.tokens_24h, 0);
}

#[test]
fn five_native_schemas_preserve_cache_and_reasoning_accounting() {
    let t = temp();
    let now = now_ms();
    let values = [
        ("codex", "one.jsonl", codex(now - 1000, 100)),
        ("claude", "one.jsonl", format!("{}\n",json!({"timestamp":iso(now-1000),"message":{"id":"m","model":"claude-sonnet","usage":{"input_tokens":50,"output_tokens":20,"cache_read_input_tokens":40,"cache_creation":{"ephemeral_5m_input_tokens":10}}}}))),
        ("grok", "updates.jsonl", format!("{}\n",json!({"timestamp_us":(now-1000)*1000,"params":{"update":{"type":"turn_completed","model":"grok-4","usage":{"inputTokens":100,"outputTokens":20,"cachedReadTokens":50,"reasoningTokens":5}}}}))),
        ("antigravity", "transcript.jsonl", format!("{}\n",json!({"type":"PLANNER_RESPONSE","created_at":iso(now-1000),"model":"gemini-pro","input_tokens":50,"output_tokens":20,"cache_read_tokens":50}))),
        ("gemini", "session-1.json", json!({"sessionId":"one","messages":[{"timestamp":iso(now-1000),"model":"gemini-pro","tokens":{"input":100,"output":20,"cached":50,"thoughts":5}}]}).to_string()),
    ];
    let sources: Vec<_> = values
        .iter()
        .map(|(h, n, v)| {
            let root = t.path().join(h);
            write(&root.join(n), v);
            Source {
                root,
                harness: (*h).into(),
                accounts: vec![],
            }
        })
        .collect();
    let mut scanner = Scanner::default();
    let scan = scanner.scan(&sources, now).unwrap();
    assert_eq!(scan.samples.len(), 5);
    for (_, _, s) in &scan.samples {
        assert_eq!(s.tokens.total(), 120);
    }
    assert_eq!(scanner.scan(&sources, now + 1000).unwrap().bytes_read, 0);
    let later = scanner.scan(&sources, now + 16 * MINUTE).unwrap();
    assert_eq!(
        Metrics::from_samples(later.samples.iter().map(|(_, _, s)| s), now + 16 * MINUTE).velocity,
        0.
    );
}

#[test]
fn vendor_export_preserves_observation_age_and_rejects_bad_windows() {
    let t = temp();
    let l = loc(&t);
    let now = now_ms();
    fs::create_dir_all(&l.home).unwrap();
    let c = registry(&l.config);
    add(&c, "codex-local", "codex");
    let path = l.config.join("active-accounts/telemetry-cache.json");
    let export = json!({"schemaVersion":1,"accounts":[{"profileId":"codex-local","harness":"codex","observedAtMs":now-60000,"planType":"pro","vendorLimits":[{"group":"All models","windowLabel":"Weekly","usedPct":85.0,"resetAtMs":now+60000}]}]});
    write(&path, &export.to_string());
    let mut observer = Observer::default();
    let s = observer.read(&l, now).unwrap();
    assert_eq!(s.accounts[0].limits[0].observed_at, now - 60000);
    assert_eq!(s.accounts[0].plan_type.as_deref(), Some("pro"));
    let mut invalid = export;
    invalid["accounts"][0]["vendorLimits"][0]["usedPct"] = json!(-1);
    write(&path, &invalid.to_string());
    let s = Observer::default().read(&l, now).unwrap();
    assert!(s.accounts[0].limits.is_empty());
    assert!(!s.notices.is_empty());
    let retained = observer.read(&l, now + 1000).unwrap();
    assert_eq!(retained.accounts[0].limits[0].used_pct, 85.);
    assert_eq!(retained.accounts[0].limits[0].observed_at, now - 60000);
}

#[test]
fn quota_only_codex_events_update_limits_without_inventing_usage() {
    let t = temp();
    let now = now_ms();
    write(
        &t.path().join("one.jsonl"),
        &format!(
            "{}\n",
            json!({"type":"event_msg","timestamp":iso(now),"payload":{"type":"token_count","info":null,"rate_limits":{"primary":{"used_percent":79.0,"window_minutes":300,"resets_at":(now+60000)/1000}}}})
        ),
    );
    let scan = Scanner::default()
        .scan(
            &[Source {
                root: t.path().into(),
                harness: "codex".into(),
                accounts: vec!["codex:one".into()],
            }],
            now,
        )
        .unwrap();
    assert!(scan.samples.is_empty());
    assert_eq!(scan.limits["codex:one"][0].used_pct, 79.);
}

#[test]
fn account_logs_cannot_replace_a_newer_provider_quota_or_drop_local_budget() {
    use trogdor::model::{Observation, Provider, QuotaWindow};
    let dir = temp();
    let now = now_ms();
    let store = Store::open(dir.path().join("private")).unwrap();
    store.add(Provider::Codex, "work", Some(1000)).unwrap();
    store
        .observe(
            "work",
            &Observation {
                observed_at_ms: now,
                source: "provider_rate_limits".into(),
                windows: vec![
                    QuotaWindow {
                        key: "weekly".into(),
                        label: "Weekly".into(),
                        used_pct: 88.,
                        resets_at_ms: Some(now + 60000),
                    },
                    QuotaWindow {
                        key: "local-daily".into(),
                        label: "Your rolling 24h token budget".into(),
                        used_pct: 10.,
                        resets_at_ms: None,
                    },
                ],
                tokens_24h: 100,
                tokens_per_minute: 0.,
                usage_complete: true,
                quota_complete: true,
                note: None,
            },
        )
        .unwrap();
    let log = |at, pct| {
        format!(
            "{}\n",
            json!({"timestamp":iso(at),"type":"event_msg","payload":{"type":"token_count","info":null,"rate_limits":{"secondary":{"used_percent":pct,"window_minutes":10080,"resets_at":(now+60000)/1000}}}})
        )
    };
    let path = store.root.join("profiles/work/sessions/one.jsonl");
    write(&path, &log(now - 60000, 20));
    let mut observer = Observer::default();
    let s = observer.standalone(&store, now).unwrap();
    assert_eq!(s.accounts[0].limits[0].used_pct, 88.);
    assert_eq!(s.accounts[0].vendor_source, "Provider quota probe");
    assert!(s.accounts[0].limits[1].local_budget);
    write(
        &path,
        &format!("{}{}", log(now - 60000, 20), log(now + 1000, 90)),
    );
    let s = observer.standalone(&store, now + 2000).unwrap();
    assert_eq!(s.accounts[0].limits[0].used_pct, 90.);
    assert_eq!(s.accounts[0].vendor_source, "Account-owned session log");
    assert!(s.accounts[0].limits[1].local_budget);
    assert!(s.accounts[0].limits[0].fresh(now + 2000));
    assert!(!s.accounts[0].limits[0].fresh(now + 60000));
    // Display-only observations never rewrite routing's provider probe.
    assert_eq!(
        store.snapshot(now).unwrap().accounts[0]
            .observation
            .as_ref()
            .unwrap()
            .windows[0]
            .used_pct,
        88.
    );
    store
        .observe(
            "work",
            &Observation::unknown(now + 3000, "Quota probe failed"),
        )
        .unwrap();
    let failed = observer.standalone(&store, now + 3000).unwrap();
    let retained = failed.accounts[0]
        .limits
        .iter()
        .find(|l| !l.local_budget)
        .unwrap();
    assert_eq!(retained.used_pct, 88.);
    assert!(retained.unconfirmed);
    assert!(!retained.fresh(now + 3000));
}

#[test]
fn exported_vendor_windows_keep_identity_and_do_not_become_fresh_after_reset() {
    let dir = temp();
    let l = loc(&dir);
    let now = now_ms();
    fs::create_dir_all(&l.home).unwrap();
    let c = registry(&l.config);
    for h in ["claude", "codex", "antigravity"] {
        add(&c, &format!("{h}-local"), h);
    }
    let rows:Vec<_>=["claude","codex","antigravity"].into_iter().enumerate().map(|(i,h)|json!({
        "profileId":format!("{h}-local"),"harness":h,"observedAtMs":now-1000,"vendorLimits":[
            {"group":if h=="antigravity" {"Gemini Pro"}else{"All models"},"windowLabel":"5-Hour","usedPct":20+i*10,"resetAtMs":now+5000},
            {"group":"All models","windowLabel":"Weekly","usedPct":50+i*10,"resetAtMs":now+86400000}
        ]})).collect();
    let path = l.config.join("active-accounts/telemetry-cache.json");
    write(
        &path,
        &json!({"schemaVersion":1,"accounts":rows}).to_string(),
    );
    let mut observer = Observer::default();
    let s = observer.read(&l, now).unwrap();
    for a in &s.accounts {
        assert_eq!(a.limits.len(), 2);
        assert!(a.limits.iter().all(|l| l.fresh(now)));
        assert_eq!(a.vendor_source, "Crew telemetry export");
    }
    let after = observer.read(&l, now + 6000).unwrap();
    for a in &after.accounts {
        assert!(a.limits.iter().any(|l| !l.fresh(now + 6000)));
        assert!(a.limits.iter().all(|l| l.observed_at == now - 1000));
    }
    let mut hostile = rows.clone();
    hostile.push(rows[0].clone());
    write(
        &path,
        &json!({"schemaVersion":1,"accounts":hostile}).to_string(),
    );
    let denied = Observer::default().read(&l, now).unwrap();
    assert!(denied.accounts.iter().all(|a| a.limits.is_empty()));
    assert!(!denied.notices.is_empty());
}

#[test]
fn independent_observer_reads_and_updates_native_burn_with_no_crew_install() {
    let t = temp();
    let l = loc(&t);
    let now = now_ms();
    let path = l.home.join(".codex/sessions/native.jsonl");
    write(&path, &codex(now - 1000, 100));
    let mut observer = Observer::default();
    let first = observer.read_independent(&l, now).unwrap();
    assert_eq!(first.accounts.len(), 1);
    assert_eq!(first.metrics.tokens_24h, 120);
    assert!(!first.metrics.from_crew);
    write(
        &path,
        &format!("{}{}", codex(now - 1000, 100), codex(now, 300)),
    );
    let next = observer.read_independent(&l, now + 1000).unwrap();
    assert_eq!(next.metrics.tokens_24h, 320);
    assert!(next.metrics.tokens_1m > 0);
    assert!(!l.config.exists());
    // A broken optional registry must not stop native monitoring either.
    write(&l.config.join("ledger.db"), "not a database");
    assert_eq!(
        observer
            .read_independent(&l, now + 2000)
            .unwrap()
            .metrics
            .tokens_24h,
        320
    );
}

#[test]
fn antigravity_scanner_skips_step_outputs_and_grok_reads_model_usage() {
    let t = temp();
    let now = now_ms();
    let agy_root = t.path().join("agy");
    write(
        &agy_root.join("conv-1/.system_generated/steps/1/output.txt"),
        "step output ignored",
    );
    write(
        &agy_root.join("conv-1/.system_generated/logs/transcript.jsonl"),
        &format!(
            "{}\n",
            json!({"type":"PLANNER_RESPONSE","created_at":iso(now + 1000),"model":"gemini-pro","input_tokens":50,"output_tokens":20,"cache_read_tokens":30})
        ),
    );
    let grok_root = t.path().join("grok");
    write(
        &grok_root.join("session-1/updates.jsonl"),
        &format!(
            "{}\n",
            json!({"timestamp_us":(now - 500)*1000,"params":{"update":{"sessionUpdate":"turn_completed","usage":{"inputTokens":100,"outputTokens":20,"cachedReadTokens":50,"modelUsage":{"grok-4-code":{"totalTokens":120}}}}}})
        ),
    );
    let sources = vec![
        Source {
            root: agy_root,
            harness: "antigravity".into(),
            accounts: vec![],
        },
        Source {
            root: grok_root,
            harness: "grok".into(),
            accounts: vec![],
        },
    ];
    let scan = Scanner::default().scan(&sources, now).unwrap();
    assert!(scan.partial.is_empty());
    assert_eq!(scan.samples.len(), 2);
    let agy = scan
        .samples
        .iter()
        .find(|(h, _, _)| h == "antigravity")
        .unwrap();
    assert_eq!(agy.2.tokens.total(), 100);
    let grok = scan.samples.iter().find(|(h, _, _)| h == "grok").unwrap();
    assert_eq!(grok.2.model, "grok-4-code");
    assert_eq!(grok.2.tokens.total(), 120);
}

#[cfg(unix)]
#[test]
fn native_log_symlink_and_unscanned_provider_do_not_break_usage_freshness_or_attribution() {
    use std::os::unix::fs::symlink;
    let t = temp();
    let l = loc(&t);
    let now = now_ms();
    let c = registry(&l.config);
    add(&c, "claude-local", "claude");
    add(&c, "secondary", "claude");
    add(&c, "copilot-local", "copilot");
    let native_projects = l.home.join(".claude/projects");
    write(
        &native_projects.join("proj/subagents/agent-1.jsonl"),
        &format!(
            "{}\n",
            json!({"timestamp":iso(now-1000),"sessionId":"sess-owned","message":{"id":"m1","model":"claude-sonnet-4-5","usage":{"input_tokens":100,"output_tokens":20}}})
        ),
    );
    write(
        &native_projects.join("proj/unowned.jsonl"),
        &format!(
            "{}\n",
            json!({"timestamp":iso(now-1000),"message":{"id":"m2","model":"claude-sonnet-4-5","usage":{"input_tokens":50,"output_tokens":10}}})
        ),
    );
    let secondary_root = l.home.join(".claude-secondary");
    fs::create_dir_all(&secondary_root).unwrap();
    symlink(&native_projects, secondary_root.join("projects")).unwrap();
    write(
        &secondary_root.join("history.jsonl"),
        "{\"sessionId\":\"sess-owned\"}\n",
    );
    let mut observer = Observer::default();
    let s = observer.read_independent(&l, now).unwrap();
    // Unscanned copilot must not zero out aggregate observed_at when claude was scanned.
    assert_eq!(s.metrics.observed_at, now);
    assert!(s.metrics.fresh(now));
    assert_eq!(s.metrics.tokens_24h, 180);
    let secondary = s.accounts.iter().find(|a| a.id == "secondary").unwrap();
    assert_eq!(secondary.coverage, "Shared local logs");
    assert_eq!(secondary.metrics.tokens_24h, 120);
    // Unattributed session in shared native dir stays provider-level, not assigned to claude-local.
    let local = s.accounts.iter().find(|a| a.id == "claude-local").unwrap();
    assert_eq!(local.metrics.tokens_24h, 0);
    let claude = s.providers.iter().find(|p| p.harness == "claude").unwrap();
    assert_eq!(claude.unassigned_tokens_24h, 60);
}

#[test]
fn monitor_stop_uses_actual_ownership_even_when_heartbeat_disagrees() {
    let t = temp();
    let store = Store::open(t.path().join("state")).unwrap();
    // A closed/crashed process can leave a recent heartbeat but no owner.
    store.heartbeat(now_ms()).unwrap();
    service::stop(&store).unwrap();
    assert!(!store.snapshot(now_ms()).unwrap().service_running());
    // A newly started owner can hold the lock before its first heartbeat.
    let owner = service::lock(&store).unwrap();
    let other = store.clone();
    let (sent, received) = std::sync::mpsc::channel();
    let stopper = std::thread::spawn(move || sent.send(service::stop(&other)).unwrap());
    assert!(
        received
            .recv_timeout(std::time::Duration::from_millis(50))
            .is_err()
    );
    drop(owner);
    received
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap()
        .unwrap();
    stopper.join().unwrap();
    let monitor = service::Embedded::start(store.clone()).unwrap();
    for _ in 0..100 {
        if store.snapshot(now_ms()).unwrap().service_running() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(store.snapshot(now_ms()).unwrap().service_running());
    service::stop(&store).unwrap();
    drop(monitor);
    assert!(!store.snapshot(now_ms()).unwrap().service_running());
}
