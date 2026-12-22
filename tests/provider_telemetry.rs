//! Permanent build-gate regression suite for all four primary providers:
//! Antigravity, Codex, Claude, and Grok.
//!
//! Covers BOTH provider quota parsing/caching/reset/failure contracts AND local
//! usage log discovery, parsing, attribution, multi-account anti-starvation,
//! idempotent re-reads, and valuation/metrics rollups.
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use trogdor::{
    analytics::{DAY, HOUR, MINUTE, Metrics},
    crew::{Locations, Observer},
    model::{Account, Observation, Policy, Provider, Readiness, readiness},
    quota::{
        Collector, PersistedQuota, RefreshOptions, SOURCE_ANTIGRAVITY, parse_antigravity,
        parse_antigravity_api, parse_claude, parse_codex_api, parse_codex_reset_credits,
        parse_grok, parse_grok_cursor, reset_is_estimate,
    },
    usage::{Limit, Scanner, Source},
};

fn iso_ms(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .expect("valid timestamp")
        .to_rfc3339()
}

// =============================================================================
// 1. ANTIGRAVITY — QUOTA & LOCAL USAGE
// =============================================================================

#[test]
fn antigravity_quota_contract_covers_live_exhausted_disabled_5h_and_hostile_payloads() {
    let now = 1_796_195_400_000_i64; // 2026-12-02 UTC
    let weekly_reset = now + 3 * DAY;
    let five_h_reset = now + 3 * HOUR;

    // Live 4-window retrieveUserQuotaSummary payload (Gemini + Claude/GPT pools).
    let live = json!({
        "groups": [
            {
                "displayName": "Gemini Models",
                "buckets": [
                    {
                        "bucketId": "gemini-weekly",
                        "displayName": "Weekly Limit Remaining",
                        "window": "weekly",
                        "remainingFraction": 0.0015,
                        "resetTime": iso_ms(weekly_reset)
                    },
                    {
                        "bucketId": "gemini-5h",
                        "displayName": "Five Hour Limit Remaining",
                        "window": "5h",
                        "remainingFraction": 0.9997,
                        "resetTime": iso_ms(five_h_reset)
                    }
                ]
            },
            {
                "displayName": "Claude and GPT models",
                "buckets": [
                    {"bucketId": "3p-weekly", "displayName": "Weekly Limit Remaining", "remainingFraction": 1.0},
                    {"bucketId": "3p-5h", "displayName": "Five Hour Limit Remaining", "remainingFraction": 1.0}
                ]
            }
        ]
    });

    let probe = parse_antigravity_api(&live).expect("valid 4-window Antigravity payload");
    assert_eq!(probe.windows.len(), 4);
    assert_eq!(probe.windows[0].label, "Gemini Models · Five Hour Limit");
    assert_eq!(probe.windows[1].label, "Gemini Models · Weekly Limit");
    assert!((probe.windows[1].used_pct - 99.85).abs() < 1e-6);
    assert_eq!(probe.windows[1].resets_at_ms, Some(weekly_reset));

    // Exhausted weekly window MUST gate routing to Limited even when 5h pool is ~0% used.
    let acct = Account {
        id: "ag-test".into(),
        provider: Provider::Antigravity,
        enabled: true,
        daily_token_limit: None,
        authenticated: true,
    };
    let obs = Observation {
        windows: probe.windows.clone(),
        observed_at_ms: now,
        source: SOURCE_ANTIGRAVITY.into(),
        quota_complete: true,
        ..Observation::unknown(now, "test")
    };
    assert_eq!(
        readiness(&acct, Some(&obs), &Policy::default(), now),
        Readiness::Limited
    );

    // Exhausted weekly (proto3 omitted 0.0) + disabled gemini-5h MUST still succeed as 100% used.
    let exhausted_disabled_5h = json!({
        "groups": [{
            "displayName": "Gemini Models",
            "buckets": [
                {"bucketId": "gemini-weekly", "displayName": "Weekly Limit Remaining", "resetTime": iso_ms(weekly_reset)},
                {"bucketId": "gemini-5h", "displayName": "Five Hour Limit Remaining", "disabled": true}
            ]
        }]
    });
    let ex_probe = parse_antigravity_api(&exhausted_disabled_5h)
        .expect("disabled 5h is valid when weekly is exhausted");
    assert_eq!(ex_probe.windows.len(), 1);
    assert_eq!(ex_probe.windows[0].used_pct, 100.0);

    // Disabled gemini-5h while weekly still has headroom MUST fail closed!
    let bad_disabled_5h = json!({
        "groups": [{
            "displayName": "Gemini Models",
            "buckets": [
                {"bucketId": "gemini-weekly", "displayName": "Weekly Limit Remaining", "remainingFraction": 0.4, "resetTime": iso_ms(weekly_reset)},
                {"bucketId": "gemini-5h", "displayName": "Five Hour Limit Remaining", "disabled": true}
            ]
        }]
    });
    assert!(parse_antigravity_api(&bad_disabled_5h).is_err());

    // Moving full-window reset estimates are flagged conservatively.
    let est_limit = Limit {
        label: "Gemini Models · Weekly Limit".into(),
        used_pct: 0.0,
        reset_at: Some(now + 7 * DAY),
        observed_at: now,
        local_budget: false,
        unconfirmed: false,
    };
    assert!(reset_is_estimate("antigravity", &est_limit));

    // CLI TSV parser parity for exhausted weekly + disabled 5h.
    let cli_exhausted = format!(
        "Gemini Models\tWeekly Limit Remaining\t0%\t{}\nGemini Models\tFive Hour Limit Remaining\tdisabled\n",
        iso_ms(weekly_reset)
    );
    let cli_probe = parse_antigravity(&cli_exhausted).expect("valid CLI TSV exhausted payload");
    assert_eq!(cli_probe.windows[0].used_pct, 100.0);
}

#[test]
fn antigravity_usage_scanner_handles_null_fields_and_prevents_multi_account_starvation() {
    let dir = tempfile::tempdir().unwrap();
    let now = trogdor::now_ms();

    // Account A ("antigravity-local") has 550 newer transcripts (> MAX_FILES_PER_PROVIDER=512).
    let local_brain = dir.path().join("local-brain");
    // Account B ("antigravity-drestablet") has 1 older transcript (3 days ago) with explicit JSON nulls.
    let second_brain = dir.path().join("drestablet-brain");

    let second_logs = second_brain
        .join("conv-drestablet")
        .join(".system_generated/logs");
    fs::create_dir_all(&second_logs).unwrap();
    let second_line = json!({
        "step_index": 1,
        "source": "MODEL",
        "type": "PLANNER_RESPONSE",
        "status": "DONE",
        "created_at": iso_ms(now - 3 * DAY),
        "model": "gemini-4-neon-high",
        "input_tokens": 21016,
        "output_tokens": 154,
        "cache_read_tokens": 1000,
        "cache_write_tokens": null,
        "reasoning_tokens": null
    });
    fs::write(
        second_logs.join("transcript.jsonl"),
        format!("{second_line}\n"),
    )
    .unwrap();

    // Ensure Account A's files are created after Account B so their mtimes are strictly newer.
    std::thread::sleep(std::time::Duration::from_millis(20));
    for i in 0..550 {
        let conv_logs = local_brain
            .join(format!("conv-{i:04}"))
            .join(".system_generated/logs");
        fs::create_dir_all(&conv_logs).unwrap();
        let line = json!({
            "type": "PLANNER_RESPONSE",
            "created_at": iso_ms(now - 10 * MINUTE - (i as i64) * 1000),
            "model": "gemini-4-neon-high",
            "input_tokens": 100,
            "output_tokens": 20,
            "cache_read_tokens": 0
        });
        fs::write(conv_logs.join("transcript.jsonl"), format!("{line}\n")).unwrap();
    }

    let sources = vec![
        Source {
            root: local_brain,
            harness: "antigravity".into(),
            accounts: vec!["antigravity:antigravity-local".into()],
        },
        Source {
            root: second_brain,
            harness: "antigravity".into(),
            accounts: vec!["antigravity:antigravity-drestablet".into()],
        },
    ];

    let mut scanner = Scanner::default();
    let scan = scanner.scan(&sources, now).unwrap();

    let drestablet_samples: Vec<_> = scan
        .samples
        .iter()
        .filter(|(h, owners, _)| {
            h == "antigravity"
                && owners
                    .iter()
                    .any(|o| o == "antigravity:antigravity-drestablet")
        })
        .map(|(_, _, s)| s)
        .collect();
    assert_eq!(
        drestablet_samples.len(),
        1,
        "Busy sibling account (>512 files) must NEVER evict or starve second Antigravity account"
    );
    let m = Metrics::from_samples(drestablet_samples.into_iter(), now);
    assert_eq!(m.tokens_7d, 22_170);
    assert!(m.estimated_api_7d > 0.0);
    assert_eq!(m.windows.d7.top_models[0].model, "gemini-4-neon-high");

    // All-null token object in Antigravity MUST fail closed (mark partial, emit zero samples).
    let null_dir = dir
        .path()
        .join("null-brain/conv-null/.system_generated/logs");
    fs::create_dir_all(&null_dir).unwrap();
    fs::write(
        null_dir.join("transcript.jsonl"),
        format!(
            "{}\n",
            json!({
                "type": "PLANNER_RESPONSE",
                "created_at": iso_ms(now - MINUTE),
                "model": "gemini-4-neon-high",
                "input_tokens": null,
                "output_tokens": null,
                "cache_read_tokens": null
            })
        ),
    )
    .unwrap();
    let mut null_scanner = Scanner::default();
    let null_scan = null_scanner
        .scan(
            &[Source {
                root: dir.path().join("null-brain"),
                harness: "antigravity".into(),
                accounts: vec!["antigravity:test".into()],
            }],
            now,
        )
        .unwrap();
    assert!(null_scan.samples.is_empty());
    assert!(null_scan.partial.contains("antigravity"));
}

// =============================================================================
// 2. CODEX — QUOTA & LOCAL USAGE
// =============================================================================

#[test]
fn codex_quota_contract_covers_promax_weekly_dual_windows_reset_credits_and_hostile() {
    let now = 1_796_195_400_000_i64;

    // Live ProMax shape: weekly-only primary_window + secondary_window: null + embedded reset credits.
    let promax = json!({
        "plan_type": "promax",
        "rate_limit": {
            "primary_window": {
                "used_percent": 4.0,
                "limit_window_seconds": 604800,
                "reset_at": 1_796_796_600
            },
            "secondary_window": null
        },
        "rate_limit_reset_credits": {
            "available_count": 2,
            "credits": [
                {
                    "status": "available",
                    "title": "Weekly reset credit",
                    "expires_at": "2026-12-30T00:00:00Z"
                }
            ]
        }
    });
    let p = parse_codex_api(&promax).expect("valid Codex ProMax payload");
    assert_eq!(p.plan.as_deref(), Some("promax"));
    assert_eq!(p.windows.len(), 1);
    assert_eq!(p.windows[0].key, "weekly");
    assert_eq!(p.windows[0].label, "Weekly allowance");
    assert_eq!(p.windows[0].used_pct, 4.0);
    assert_eq!(p.windows[0].resets_at_ms, Some(1_796_796_600_000));

    let rc = parse_codex_reset_credits(&promax["rate_limit_reset_credits"], now)
        .expect("embedded reset credits parse");
    assert_eq!(rc.available_count, 2);
    assert_eq!(rc.items[0].title, "Weekly reset credit");

    // Dual-window Plus/Pro shape.
    let dual = json!({
        "plan_type": "pro",
        "rate_limit": {
            "primary_window": {"used_percent": 18.5, "limit_window_seconds": 18000, "reset_at": "1796213400000"},
            "secondary_window": {"used_percent": 62.0, "limit_window_seconds": 604800, "reset_at": "2026-12-08T00:00:00Z"}
        }
    });
    let p2 = parse_codex_api(&dual).expect("valid dual-window Codex payload");
    assert_eq!(p2.windows.len(), 2);
    assert_eq!(p2.windows[0].key, "five-hour");
    assert_eq!(p2.windows[0].resets_at_ms, Some(1_796_213_400_000));
    assert_eq!(p2.windows[1].key, "weekly");

    // Hostile payloads fail closed.
    for bad in [
        json!({}),
        json!({"rate_limit": {"primary_window": {"used_percent": -5, "limit_window_seconds": 18000}}}),
        json!({"rate_limit": {"primary_window": {"used_percent": 105, "limit_window_seconds": 18000}}}),
        json!({"rate_limit": {"primary_window": {"used_percent": 10, "limit_window_seconds": 0}}}),
    ] {
        assert!(parse_codex_api(&bad).is_err(), "must reject {bad}");
    }
}

#[test]
fn codex_usage_scanner_handles_cumulative_deltas_segment_resets_and_rate_limits() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = dir.path().join("sessions/2026/12/02");
    fs::create_dir_all(&sessions).unwrap();
    let now = trogdor::now_ms();
    let t1 = now - 20 * MINUTE;
    let t2 = now - 10 * MINUTE;
    let t3 = now - 5 * MINUTE;
    let t4 = now - 2 * MINUTE;

    let lines = [
        json!({"timestamp": iso_ms(t1), "type": "session_meta", "payload": {"id": "codex-sess-1"}}),
        json!({"timestamp": iso_ms(t1), "type": "turn_context", "payload": {"model": "gpt-6-astra"}}),
        // Turn 1 cumulative: 1000 input (incl 400 cached) + 200 output (incl 50 reasoning) = 1200 total.
        json!({"timestamp": iso_ms(t1), "type": "event_msg", "payload": {
            "type": "token_count",
            "info": {"total_token_usage": {
                "input_tokens": 1000, "output_tokens": 200,
                "cached_input_tokens": 400, "reasoning_output_tokens": 50
            }},
            "rate_limits": {"primary": {"used_percent": 4.0, "window_minutes": 10080, "resets_at": (now / 1000) + 604800}}
        }}),
        // Duplicate snapshot (no growth) -> delta 0.
        json!({"timestamp": iso_ms(t2), "type": "event_msg", "payload": {
            "type": "token_count",
            "info": {"total_token_usage": {
                "input_tokens": 1000, "output_tokens": 200,
                "cached_input_tokens": 400, "reasoning_output_tokens": 50
            }}
        }}),
        // Turn 2 cumulative growth: +500 input (incl +200 cached), +100 output -> +600 total.
        json!({"timestamp": iso_ms(t3), "type": "event_msg", "payload": {
            "type": "token_count",
            "info": {"total_token_usage": {
                "input_tokens": 1500, "output_tokens": 300,
                "cached_input_tokens": 600, "reasoning_output_tokens": 80
            }}
        }}),
        // Segment reset (compaction/new counter starting at 300 input + 50 output) -> +350 total.
        json!({"timestamp": iso_ms(t4), "type": "event_msg", "payload": {
            "type": "token_count",
            "info": {"total_token_usage": {
                "input_tokens": 300, "output_tokens": 50,
                "cached_input_tokens": 100, "reasoning_output_tokens": 10
            }}
        }}),
    ];
    let body: String = lines.iter().map(|v| format!("{v}\n")).collect();
    fs::write(sessions.join("rollout.jsonl"), body).unwrap();

    let sources = vec![Source {
        root: dir.path().join("sessions"),
        harness: "codex".into(),
        accounts: vec!["codex:codex-local".into()],
    }];
    let mut scanner = Scanner::default();
    let scan = scanner.scan(&sources, now).unwrap();
    assert!(scan.partial.is_empty());
    let m = Metrics::from_samples(scan.samples.iter().map(|(_, _, s)| s), now);
    // 1200 + 0 + 600 + 350 = 2150 total tokens (cache_read is never double-counted with input).
    assert_eq!(m.tokens_1h, 2150);
    assert_eq!(m.tokens_24h, 2150);
    assert_eq!(m.top_models[0].model, "gpt-6-astra");
    assert!(m.estimated_api_7d > 0.0);
    assert_eq!(scan.limits["codex:codex-local"][0].used_pct, 4.0);
}

// =============================================================================
// 3. CLAUDE — QUOTA (DIRECT + NATIVE ~/.claude.json) & LOCAL USAGE
// =============================================================================

#[test]
fn claude_quota_contract_covers_null_5h_scoped_models_extra_usage_and_hostile() {
    // Live shape: five_hour: null, seven_day: 16%, model_scoped + extra_usage.
    let live = json!({
        "rate_limits_available": true,
        "subscription_type": "max",
        "rate_limits": {
            "five_hour": null,
            "seven_day": {"utilization": 16.0, "resets_at": "2026-12-07T14:00:00Z"},
            "model_scoped": [
                {"display_name": "Fable", "utilization": 7.5, "resets_at": "2026-12-07T14:00:00Z"}
            ],
            "extra_usage": {
                "is_enabled": true,
                "used_credits": -0.0,
                "monthly_limit": 200.0,
                "utilization": 0.0
            }
        }
    });
    let probe = parse_claude(&live).expect("valid Claude payload with null five_hour");
    assert_eq!(probe.plan.as_deref(), Some("max"));
    assert_eq!(probe.windows.len(), 2);
    assert_eq!(probe.windows[0].label, "Weekly · All models");
    assert_eq!(probe.windows[0].used_pct, 16.0);
    assert_eq!(probe.windows[1].label, "Weekly · Fable");
    let eu = probe.extra_usage.expect("extra_usage parsed");
    assert!(eu.is_enabled);
    assert_eq!(eu.used_credits, Some(0.0));
    assert!(!eu.used_credits.unwrap().is_sign_negative());

    // Hostile payloads fail closed.
    for bad in [
        json!({"rate_limits_available": false, "rate_limits": {"seven_day": {"utilization": 10}}}),
        json!({"rate_limits_available": true, "rate_limits": {}}),
        json!({"rate_limits_available": true, "rate_limits": {"seven_day": {"utilization": 101}}}),
        json!({"rate_limits_available": true, "rate_limits": {"seven_day": {"utilization": -1}}}),
    ] {
        assert!(parse_claude(&bad).is_err(), "must reject {bad}");
    }
}

#[tokio::test]
async fn claude_native_collector_recovers_large_home_dot_claude_json_without_confirming() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let dot_claude = home.join(".claude");
    fs::create_dir_all(dot_claude.join("projects")).unwrap();
    let now = trogdor::now_ms();
    let fetched_at = now - 60_000;

    // Pad $HOME/.claude.json past 300 KiB (> 256 KiB HTTP/credential limit) to mirror live Claude Code.
    let large_native_json = json!({
        "oauthAccount": {"accountUuid": "native-acct-uuid"},
        "cachedUsageUtilization": {
            "accountUuid": "native-acct-uuid",
            "fetchedAtMs": fetched_at,
            "utilization": {
                "five_hour": null,
                "seven_day": {"utilization": 16, "resets_at": iso_ms(now + 5 * DAY)}
            }
        },
        "projectsCachePadding": "x".repeat(310_000)
    });
    fs::write(home.join(".claude.json"), large_native_json.to_string()).unwrap();
    // Empty stub inside ~/.claude/.claude.json must NOT shadow $HOME/.claude.json for native Claude.
    fs::write(dot_claude.join(".claude.json"), "{}").unwrap();

    let mut snap = trogdor::crew::Snapshot {
        observed_at: now,
        accounts: vec![trogdor::crew::Account {
            key: "claude:claude-local".into(),
            id: "claude-local".into(),
            harness: "claude".into(),
            label: "claude · native".into(),
            root: dot_claude.clone(),
            ..Default::default()
        }],
        ..Default::default()
    };

    // Seed collector with a failed/locked prior state inside the cooldown window so no network/CLI runs,
    // exercising the pure local native snapshot recovery path.
    let mut persisted = BTreeMap::new();
    persisted.insert(
        "claude:claude-local".into(),
        PersistedQuota {
            root: dot_claude,
            checked_at_ms: now - 5_000,
            limits: vec![],
            plan: None,
            confirmed: false,
            error: Some("Keychain access required (macOS -25293).".into()),
            source: None,
            cli_attempted_at_ms: 0,
            reset_credits: None,
            extra_usage: None,
            retry_at_ms: now + 60_000,
            rate_limit_attempts: 1,
            native_attempted_at_ms: now - 5_000,
            session_refresh_attempted_at_ms: 0,
        },
    );

    let mut collector = Collector::default();
    collector.load_persisted(persisted);
    let dirty = collector
        .refresh_with_options(
            &mut snap,
            &home,
            &Default::default(),
            RefreshOptions {
                allow_native_fallback: true,
                ..Default::default()
            },
        )
        .await;
    assert!(
        dirty,
        "native ~/.claude.json recovery must populate cached limits"
    );
    let acct = &snap.accounts[0];
    assert_eq!(acct.limits.len(), 1);
    assert_eq!(acct.limits[0].used_pct, 16.0);
    assert_eq!(acct.limits[0].observed_at, fetched_at);
    assert!(
        acct.limits[0].unconfirmed,
        "local native cache must stay unconfirmed and never authorize automatic routing"
    );

    // Symlinked $HOME/.claude.json MUST fail closed (never read across a symlink).
    #[cfg(unix)]
    {
        let sym_dir = tempfile::tempdir().unwrap();
        let sym_home = sym_dir.path().canonicalize().unwrap();
        let sym_claude = sym_home.join(".claude");
        fs::create_dir_all(&sym_claude).unwrap();
        let target = sym_dir.path().join("outside.json");
        fs::write(&target, large_native_json.to_string()).unwrap();
        std::os::unix::fs::symlink(&target, sym_home.join(".claude.json")).unwrap();

        let mut sym_snap = trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![trogdor::crew::Account {
                key: "claude:claude-local".into(),
                id: "claude-local".into(),
                harness: "claude".into(),
                label: "claude · native".into(),
                root: sym_claude.clone(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut sym_persisted = BTreeMap::new();
        sym_persisted.insert(
            "claude:claude-local".into(),
            PersistedQuota {
                root: sym_claude,
                checked_at_ms: now - 5_000,
                limits: vec![],
                plan: None,
                confirmed: false,
                error: Some("Keychain access required (macOS -25293).".into()),
                source: None,
                cli_attempted_at_ms: 0,
                reset_credits: None,
                extra_usage: None,
                retry_at_ms: now + 60_000,
                rate_limit_attempts: 1,
                native_attempted_at_ms: now - 5_000,
                session_refresh_attempted_at_ms: 0,
            },
        );
        let mut sym_collector = Collector::default();
        sym_collector.load_persisted(sym_persisted);
        let sym_dirty = sym_collector
            .refresh_with_options(
                &mut sym_snap,
                &sym_home,
                &Default::default(),
                RefreshOptions {
                    allow_native_fallback: true,
                    ..Default::default()
                },
            )
            .await;
        assert!(!sym_dirty, "symlinked ~/.claude.json must fail closed");
        assert!(sym_snap.accounts[0].limits.is_empty());
    }
}

#[test]
fn claude_usage_scanner_deduplicates_streams_accepts_null_optionals_and_rejects_malformed() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects/proj-a");
    fs::create_dir_all(&projects).unwrap();
    let now = trogdor::now_ms();

    let chunk1 = json!({
        "timestamp": iso_ms(now - 5 * MINUTE),
        "sessionId": "claude-s1",
        "message": {
            "id": "msg_stream_1",
            "model": "claude-opus-5-5",
            "usage": {
                "input_tokens": 500,
                "output_tokens": 40,
                "cache_read_input_tokens": 1000,
                "cache_creation_input_tokens": null,
                "cache_creation": {"ephemeral_5m_input_tokens": 200, "ephemeral_1h_input_tokens": 50},
                "reasoning_tokens": null
            }
        }
    });
    let chunk2 = json!({
        "timestamp": iso_ms(now - 4 * MINUTE),
        "sessionId": "claude-s1",
        "message": {
            "id": "msg_stream_1",
            "model": "claude-opus-5-5",
            "usage": {
                "input_tokens": 500,
                "output_tokens": 180,
                "cache_read_input_tokens": 1000,
                "cache_creation_input_tokens": 250,
                "reasoning_tokens": null
            }
        }
    });
    // Single-chunk message with explicit `cache_creation_input_tokens: null` MUST fall back to
    // `cache_creation.{ephemeral_5m_input_tokens, ephemeral_1h_input_tokens}` (200 + 50 = 250).
    let single_null_cache = json!({
        "timestamp": iso_ms(now - 3 * MINUTE),
        "sessionId": "claude-s-null",
        "message": {
            "id": "msg_single_null_cache",
            "model": "claude-opus-5-5",
            "usage": {
                "input_tokens": 500,
                "output_tokens": 40,
                "cache_read_input_tokens": null,
                "cache_creation_input_tokens": null,
                "cache_creation": {"ephemeral_5m_input_tokens": 200, "ephemeral_1h_input_tokens": 50},
                "reasoning_tokens": null
            }
        }
    });
    fs::write(
        projects.join("claude-s1.jsonl"),
        format!("{chunk1}\n{chunk2}\n{single_null_cache}\n"),
    )
    .unwrap();

    let sources = vec![Source {
        root: dir.path().join("projects"),
        harness: "claude".into(),
        accounts: vec!["claude:claude-local".into()],
    }];
    let mut scanner = Scanner::default();
    let scan = scanner.scan(&sources, now).unwrap();
    assert!(scan.partial.is_empty());
    let m = Metrics::from_samples(scan.samples.iter().map(|(_, _, s)| s), now);
    // msg_stream_1 (500+180+1000+250 = 1930) + msg_single_null_cache (500+40+0+250 = 790) = 2720.
    assert_eq!(m.tokens_1h, 2720);
    assert_eq!(m.top_models[0].model, "claude-opus-5-5");
    assert!(m.estimated_api_7d > 0.0);

    // Malformed string token count MUST mark Claude partial (fail closed).
    let bad_line = json!({
        "timestamp": iso_ms(now - 2 * MINUTE),
        "sessionId": "claude-s2",
        "message": {
            "id": "msg_bad",
            "model": "claude-opus-5-5",
            "usage": {"input_tokens": "999", "output_tokens": 10}
        }
    });
    fs::write(projects.join("bad.jsonl"), format!("{bad_line}\n")).unwrap();
    let scan2 = scanner.scan(&sources, now).unwrap();
    assert!(scan2.partial.contains("claude"));
}

// =============================================================================
// 4. GROK — QUOTA (UNIFIED 2.0.7 CURSOR + LEGACY xAI) & LOCAL USAGE
// =============================================================================

#[test]
fn grok_quota_contract_covers_unified_cursor_and_legacy_xai_payloads_and_hostile_inputs() {
    let start_ms = 1_795_757_782_217_i64;
    let end_weekly_ms = start_ms + 7 * DAY; // 1_796_362_582_217
    let end_monthly_ms = start_ms + 30 * DAY;

    // Live Grok 2.0.7 unified Cursor GetCurrentPeriodUsage payload (numeric string ms timestamps).
    let unified = json!({
        "billingCycleStart": start_ms.to_string(),
        "billingCycleEnd": end_weekly_ms.to_string(),
        "planUsage": {
            "remainingBonus": false,
            "autoPercentUsed": 11.676144,
            "totalPercentUsed": 11.676144
        },
        "enabled": true,
        "plan": "Ultra"
    });
    let p = parse_grok_cursor(&unified).expect("valid Grok 2.0.7 Cursor usage payload");
    assert_eq!(p.plan.as_deref(), Some("Ultra"));
    assert_eq!(p.windows.len(), 1);
    assert_eq!(p.windows[0].key, "weekly");
    assert_eq!(p.windows[0].label, "Grok · Weekly allowance");
    assert!((p.windows[0].used_pct - 11.676144).abs() < 1e-6);
    assert_eq!(p.windows[0].resets_at_ms, Some(end_weekly_ms));

    // Monthly cycle detection + Proto3 omitted 0.0 when enabled == true and billingCycleEnd valid.
    let monthly_zero = json!({
        "billingCycleStart": start_ms.to_string(),
        "billingCycleEnd": end_monthly_ms.to_string(),
        "planUsage": {},
        "enabled": true
    });
    let pm = parse_grok_cursor(&monthly_zero).expect("valid 0% active monthly cycle");
    assert_eq!(pm.windows[0].key, "monthly");
    assert_eq!(pm.windows[0].label, "Grok · Monthly allowance");
    assert_eq!(pm.windows[0].used_pct, 0.0);

    // Hostile Cursor payloads fail closed.
    for bad in [
        json!({}),
        json!({"enabled": true}),
        json!({"planUsage": {}, "enabled": true}),
        json!({"planUsage": {"totalPercentUsed": null}, "enabled": true, "billingCycleEnd": end_weekly_ms.to_string()}),
        json!({"planUsage": {"totalPercentUsed": "12.5"}, "enabled": true, "billingCycleEnd": end_weekly_ms.to_string()}),
        json!({"planUsage": {"totalPercentUsed": -1.0}}),
        json!({"planUsage": {"totalPercentUsed": 101.0}}),
        json!({"planUsage": {}, "enabled": false}),
        json!({"planUsage": {"totalPercentUsed": 10.0}, "plan": "user@example.com"}),
    ] {
        assert!(parse_grok_cursor(&bad).is_err(), "must reject {bad}");
    }

    // Numeric-string hostile timestamps must resolve to None (never epoch/garbage/overflow).
    for bad_ts in [
        json!("0"),
        json!("999999999"),
        json!("-1796362582217"),
        json!("1796362582217000"),
        json!("999999999999999999999999"),
    ] {
        let parsed = parse_grok_cursor(&json!({
            "billingCycleEnd": bad_ts,
            "planUsage": {"totalPercentUsed": 20.0}
        }))
        .unwrap();
        assert_eq!(
            parsed.windows[0].resets_at_ms, None,
            "bad timestamp {bad_ts} must map to None"
        );
    }

    // Legacy xAI /v1/billing payload still works cleanly.
    let legacy = json!({
        "subscription_tier": "SuperGrok",
        "config": {
            "creditUsagePercent": 34.5,
            "billingCycleEnd": iso_ms(end_weekly_ms)
        }
    });
    let pl = parse_grok(&legacy).expect("valid legacy Grok billing payload");
    assert_eq!(pl.plan.as_deref(), Some("SuperGrok"));
    assert_eq!(pl.windows[0].used_pct, 34.5);
    assert_eq!(pl.windows[0].resets_at_ms, Some(end_weekly_ms));
}

#[test]
fn grok_usage_observer_reads_both_unified_usage_json_and_legacy_updates_jsonl_idempotently() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let config = home.join(".config/crew");
    fs::create_dir_all(&config).unwrap();
    let now = trogdor::now_ms();

    // 1) Grok 2.0.7 unified agent-host/sessions/<id>/usage.json (active in last hour).
    let ah_sess = home.join(".grok/agent-host/sessions/sess-207");
    fs::create_dir_all(&ah_sess).unwrap();
    let usage_path = ah_sess.join("usage.json");
    let usage_v1 = json!({
        "sessionId": "sess-207",
        "updatedAt": iso_ms(now - 10 * MINUTE),
        "session": {
            "inputTokens": 5000,
            "outputTokens": 500,
            "cachedReadTokens": 4000,
            "cacheCreationTokens": 0,
            "reasoningTokens": 200,
            "totalTokens": 5500,
            "primaryModelId": "grok-4.7"
        },
        "turns": [
            {
                "turnNumber": 1,
                "endedAt": iso_ms(now - 10 * MINUTE),
                "turnId": "turn-1",
                "inputTokens": 5000,
                "outputTokens": 500,
                "cachedReadTokens": 4000,
                "cacheCreationTokens": 0,
                "reasoningTokens": 200,
                "totalTokens": 5500,
                "primaryModelId": "grok-4.7",
                "modelUsage": {
                    "grok-4.7": {"inputTokens": 5000, "outputTokens": 500, "totalTokens": 5500}
                }
            }
        ]
    });
    fs::write(&usage_path, serde_json::to_vec(&usage_v1).unwrap()).unwrap();

    // 2) Grok 1.x legacy sessions/<ws>/<id>/updates.jsonl (3 days ago, model only inside modelUsage).
    let legacy_sess = home.join(".grok/sessions/workspace-a/sess-109");
    fs::create_dir_all(&legacy_sess).unwrap();
    let legacy_line = json!({
        "timestamp_us": (now - 3 * DAY) * 1000,
        "params": {
            "update": {
                "sessionUpdate": "turn_completed",
                "usage": {
                    "inputTokens": 3000,
                    "outputTokens": 200,
                    "cachedReadTokens": 1000,
                    "cacheCreationTokens": 0,
                    "reasoningTokens": 50,
                    "modelUsage": {
                        "grok-4.7-build": {"inputTokens": 3000, "outputTokens": 200, "totalTokens": 3200}
                    }
                }
            }
        }
    });
    fs::write(
        legacy_sess.join("updates.jsonl"),
        format!("{legacy_line}\n"),
    )
    .unwrap();

    let locs = Locations::new(home, config);
    let mut observer = Observer::default();
    let snap1 = observer.read_independent(&locs, now).unwrap();
    let grok1 = snap1
        .accounts
        .iter()
        .find(|a| a.harness == "grok")
        .expect("grok native account discovered");
    assert_eq!(grok1.metrics.tokens_1h, 5500);
    assert_eq!(grok1.metrics.tokens_24h, 5500);
    assert_eq!(grok1.metrics.tokens_7d, 8700); // 5500 unified + 3200 legacy
    assert_eq!(grok1.metrics.top_models[0].model, "grok-4.7");
    assert!(grok1.metrics.estimated_api_7d > 0.0);
    let d7_models: Vec<&str> = grok1
        .metrics
        .windows
        .d7
        .top_models
        .iter()
        .map(|m| m.model.as_str())
        .collect();
    assert!(d7_models.contains(&"grok-4.7"));
    assert!(d7_models.contains(&"grok-4.7-build"));

    // Rewrite usage.json with a second turn: must NOT double-count turn 1!
    let usage_v2 = json!({
        "sessionId": "sess-207",
        "updatedAt": iso_ms(now - 2 * MINUTE),
        "session": {
            "inputTokens": 7000,
            "outputTokens": 700,
            "cachedReadTokens": 5000,
            "cacheCreationTokens": 0,
            "reasoningTokens": 250,
            "totalTokens": 7700,
            "primaryModelId": "grok-4.7"
        },
        "turns": [
            usage_v1["turns"][0],
            {
                "turnNumber": 2,
                "endedAt": iso_ms(now - 2 * MINUTE),
                "turnId": "turn-2",
                "inputTokens": 2000,
                "outputTokens": 200,
                "cachedReadTokens": 1000,
                "cacheCreationTokens": 0,
                "reasoningTokens": 50,
                "totalTokens": 2200,
                "primaryModelId": "grok-4.7"
            }
        ]
    });
    fs::write(&usage_path, serde_json::to_vec(&usage_v2).unwrap()).unwrap();
    let snap2 = observer.read_independent(&locs, now).unwrap();
    let grok2 = snap2
        .accounts
        .iter()
        .find(|a| a.harness == "grok")
        .expect("grok native account discovered on rescan");
    assert_eq!(
        grok2.metrics.tokens_1h, 7700,
        "rewriting usage.json must be idempotent without double-counting prior turns"
    );
    assert_eq!(grok2.metrics.tokens_7d, 10_900);

    // Lifecycle edge cases: transient bad turn recovers cleanly on growth, session-only fallback,
    // control-char turnId fallback, cold-tier (>7d) rewrite idempotency, truncation, and >8 MiB cap.
    let edge_dir = tempfile::tempdir().unwrap();
    let edge_sess = edge_dir.path().join("sess-edge");
    fs::create_dir_all(&edge_sess).unwrap();
    let edge_path = edge_sess.join("usage.json");
    let edge_src = vec![Source {
        root: edge_dir.path().to_path_buf(),
        harness: "grok".into(),
        accounts: vec!["grok:grok-local".into()],
    }];
    let mut edge_scanner = Scanner::default();

    // 1) Transient bad turn (future timestamp) marks grok partial...
    fs::write(
        &edge_path,
        serde_json::to_vec(&json!({
            "sessionId": "sess-edge",
            "turns": [{"turnId": "\n\t", "endedAt": iso_ms(now + 60 * MINUTE), "inputTokens": 100, "outputTokens": 10}]
        }))
        .unwrap(),
    )
    .unwrap();
    let s_bad = edge_scanner.scan(&edge_src, now).unwrap();
    assert!(s_bad.partial.contains("grok"));

    // 2) Growing clean rewrite with control-char turnIds & null primaryModelId clears sticky `bad`!
    fs::write(
        &edge_path,
        serde_json::to_vec(&json!({
            "sessionId": "sess-edge",
            "updatedAt": iso_ms(now - 5 * MINUTE),
            "turns": [
                {"turnId": "\n\t", "endedAt": iso_ms(now - 6 * MINUTE), "inputTokens": 400, "outputTokens": 50, "primaryModelId": null, "model": "grok-4.7"},
                {"turnId": "\r\x07", "endedAt": iso_ms(now - 5 * MINUTE), "inputTokens": 600, "outputTokens": 50, "primaryModelId": null, "modelUsage": {"grok-4.7": {"totalTokens": null, "inputTokens": 600}}}
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    let s_clean = edge_scanner.scan(&edge_src, now).unwrap();
    assert!(
        !s_clean.partial.contains("grok"),
        "clean whole-JSON growth rewrite must clear sticky p.bad"
    );
    let m_clean = Metrics::from_samples(s_clean.samples.iter().map(|(_, _, s)| s), now);
    assert_eq!(m_clean.tokens_1h, 1100);
    assert_eq!(m_clean.top_models[0].model, "grok-4.7");

    // 3) Session-only fallback (turns: []) + cold-tier (>7d) idempotent rewrite.
    let cold_ts = now - 20 * DAY;
    fs::write(
        &edge_path,
        serde_json::to_vec(&json!({
            "sessionId": "sess-edge",
            "updatedAt": iso_ms(cold_ts),
            "session": {"inputTokens": 900, "outputTokens": 100, "cachedReadTokens": 200, "primaryModelId": "grok-4.7"},
            "turns": []
        }))
        .unwrap(),
    )
    .unwrap();
    let s_cold1 = edge_scanner.scan(&edge_src, now).unwrap();
    let cold_sum1: u64 = s_cold1
        .daily_rollups
        .iter()
        .map(|(_, _, _, r)| r.tokens.total())
        .sum();
    assert_eq!(cold_sum1, 1000);
    fs::write(
        &edge_path,
        serde_json::to_vec(&json!({
            "sessionId": "sess-edge",
            "updatedAt": iso_ms(cold_ts + 1000),
            "session": {"inputTokens": 1400, "outputTokens": 100, "cachedReadTokens": 200, "primaryModelId": "grok-4.7", "extra": "padding-for-growth"},
            "turns": []
        }))
        .unwrap(),
    )
    .unwrap();
    let s_cold2 = edge_scanner.scan(&edge_src, now).unwrap();
    let cold_sum2: u64 = s_cold2
        .daily_rollups
        .iter()
        .map(|(_, _, _, r)| r.tokens.total())
        .sum();
    assert_eq!(
        cold_sum2, 1500,
        "rewriting cold-tier usage.json must not double-count"
    );

    // 4) Oversized (>8 MiB) usage.json is skipped cleanly and marked partial.
    {
        let big = edge_dir.path().join("sess-big");
        fs::create_dir_all(&big).unwrap();
        let f = fs::File::create(big.join("usage.json")).unwrap();
        f.set_len(8 * 1024 * 1024 + 128).unwrap();
    }
    let s_big = edge_scanner.scan(&edge_src, now).unwrap();
    assert!(s_big.partial.contains("grok"));

    // 5) Symlink escape on `.grok/agent-host/sessions` must be rejected by Observer.
    #[cfg(unix)]
    {
        let sym_dir = tempfile::tempdir().unwrap();
        let sym_home = sym_dir.path().canonicalize().unwrap();
        let outside = sym_home.join("outside-sessions/s1");
        fs::create_dir_all(&outside).unwrap();
        fs::write(
            outside.join("usage.json"),
            serde_json::to_vec(&json!({
                "sessionId": "s1",
                "updatedAt": iso_ms(now - MINUTE),
                "turns": [{"turnId": "t1", "endedAt": iso_ms(now - MINUTE), "inputTokens": 500, "outputTokens": 50, "primaryModelId": "grok-4.7"}]
            }))
            .unwrap(),
        )
        .unwrap();
        fs::create_dir_all(sym_home.join(".grok/agent-host")).unwrap();
        std::os::unix::fs::symlink(
            sym_home.join("outside-sessions"),
            sym_home.join(".grok/agent-host/sessions"),
        )
        .unwrap();
        let sym_cfg = sym_home.join(".config/crew");
        fs::create_dir_all(&sym_cfg).unwrap();
        let sym_locs = Locations::new(sym_home, sym_cfg);
        let mut sym_obs = Observer::default();
        let sym_snap = sym_obs.read_independent(&sym_locs, now).unwrap();
        let sym_grok = sym_snap
            .accounts
            .iter()
            .find(|a| a.harness == "grok")
            .unwrap();
        assert_eq!(
            sym_grok.metrics.tokens_7d, 0,
            "symlinked .grok/agent-host/sessions outside profile must never be read"
        );
    }
}

// =============================================================================
// 5. ALL FOUR PROVIDERS TOGETHER — END-TO-END OBSERVER CONTRACT
// =============================================================================

#[test]
fn all_four_providers_report_accurate_usage_models_and_never_authorize_unconfirmed_quota() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap();
    let config = home.join(".config/crew");
    fs::create_dir_all(&config).unwrap();
    let now = trogdor::now_ms();

    // Antigravity
    let ag = home.join(".gemini/antigravity-cli/brain/c1/.system_generated/logs");
    fs::create_dir_all(&ag).unwrap();
    fs::write(
        ag.join("transcript.jsonl"),
        format!(
            "{}\n",
            json!({"type":"PLANNER_RESPONSE","created_at":iso_ms(now - 5 * MINUTE),"model":"gemini-4-neon-high","input_tokens":1000,"output_tokens":200,"cache_read_tokens":300})
        ),
    )
    .unwrap();

    // Codex
    let cx = home.join(".codex/sessions/2026/12/02");
    fs::create_dir_all(&cx).unwrap();
    fs::write(
        cx.join("rollout.jsonl"),
        format!(
            "{}\n{}\n",
            json!({"timestamp":iso_ms(now - 6 * MINUTE),"type":"turn_context","payload":{"model":"gpt-6-astra"}}),
            json!({"timestamp":iso_ms(now - 5 * MINUTE),"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":2000,"output_tokens":400,"cached_input_tokens":500,"reasoning_output_tokens":100}}}})
        ),
    )
    .unwrap();

    // Claude
    let cl = home.join(".claude/projects/p1");
    fs::create_dir_all(&cl).unwrap();
    fs::write(
        cl.join("s1.jsonl"),
        format!(
            "{}\n",
            json!({"timestamp":iso_ms(now - 5 * MINUTE),"sessionId":"s1","message":{"id":"m1","model":"claude-opus-5-5","usage":{"input_tokens":800,"output_tokens":150,"cache_read_input_tokens":500,"cache_creation_input_tokens":50}}})
        ),
    )
    .unwrap();

    // Grok 2.0.7
    let gk = home.join(".grok/agent-host/sessions/g1");
    fs::create_dir_all(&gk).unwrap();
    fs::write(
        gk.join("usage.json"),
        serde_json::to_vec(&json!({
            "sessionId": "g1",
            "updatedAt": iso_ms(now - 5 * MINUTE),
            "turns": [{
                "turnId": "t1",
                "endedAt": iso_ms(now - 5 * MINUTE),
                "inputTokens": 3000,
                "outputTokens": 300,
                "cachedReadTokens": 1000,
                "primaryModelId": "grok-4.7"
            }]
        }))
        .unwrap(),
    )
    .unwrap();

    let locs = Locations::new(home, config);
    let mut observer = Observer::default();
    let snap = observer.read_independent(&locs, now).unwrap();

    for (harness, expected_tokens, expected_model) in [
        ("antigravity", 1500_u64, "gemini-4-neon-high"),
        ("codex", 2400_u64, "gpt-6-astra"),
        ("claude", 1500_u64, "claude-opus-5-5"),
        ("grok", 3300_u64, "grok-4.7"),
    ] {
        let p = snap
            .providers
            .iter()
            .find(|p| p.harness == harness)
            .unwrap_or_else(|| panic!("missing provider {harness}"));
        assert_eq!(p.metrics.tokens_1h, expected_tokens, "{harness} 1h tokens");
        assert_eq!(
            p.metrics.tokens_24h, expected_tokens,
            "{harness} 24h tokens"
        );
        assert_eq!(p.metrics.tokens_7d, expected_tokens, "{harness} 7d tokens");
        assert_eq!(
            p.metrics.top_models.first().map(|m| m.model.as_str()),
            Some(expected_model),
            "{harness} top model"
        );
        assert!(
            p.metrics.estimated_api_7d > 0.0 && p.metrics.estimated_api_7d.is_finite(),
            "{harness} estimated API USD must be positive and finite"
        );
    }

    // Unconfirmed/incomplete quota MUST NEVER authorize automatic routing for any managed provider.
    for provider in [Provider::Antigravity, Provider::Codex, Provider::Claude] {
        let acct = Account {
            id: format!("{provider}-unconfirmed"),
            provider,
            enabled: true,
            daily_token_limit: None,
            authenticated: true,
        };
        let unconfirmed = Observation {
            windows: vec![trogdor::model::QuotaWindow {
                key: "weekly".into(),
                label: "Weekly".into(),
                used_pct: 5.0,
                resets_at_ms: Some(now + 5 * DAY),
            }],
            observed_at_ms: now,
            source: "Trogdor · native Claude quota".into(),
            quota_complete: false,
            ..Observation::unknown(now, "unconfirmed")
        };
        assert_eq!(
            readiness(&acct, Some(&unconfirmed), &Policy::default(), now),
            Readiness::Unknown,
            "{provider} unconfirmed quota must never yield Ready"
        );
    }
}

#[test]
fn stale_crew_ledger_cannot_zero_out_live_local_usage_for_all_four_providers() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap().join("home");
    let config = home.join(".config/crew");
    fs::create_dir_all(&config).unwrap();
    let now = 1_796_317_200_000_i64; // 2026-12-03 UTC

    // Create a Crew SQLite ledger with registered accounts + stale/zero account_telemetry_cache
    // (mirrors the real failure mode where Crew's collector reports 0 for Codex/Grok and 1m=0
    // while local transcripts have live recent token burn).
    let ledger_path = config.join("ledger.db");
    let db = rusqlite::Connection::open(&ledger_path).unwrap();
    db.execute_batch(
        "CREATE TABLE account_profiles(
            profile_id TEXT, harness_type TEXT, slot_label TEXT, health_status TEXT,
            routing_strategy TEXT, quota_used_pct REAL, reset_at_ms INTEGER,
            total_tokens_consumed INTEGER, consumption_velocity_per_min REAL,
            est_api_value_usd REAL, total_vv_produced REAL, updated_at_ms INTEGER
        );
        CREATE TABLE account_telemetry_cache(
            profile_id TEXT, harness_type TEXT, schema_version INTEGER,
            observed_at_ms INTEGER, body TEXT
        );",
    )
    .unwrap();

    for (id, harness, label, stale_1h) in [
        ("antigravity-local", "antigravity", "AGY Local", 200_u64),
        ("claude-local", "claude", "Claude Local", 100_u64),
        ("codex-local", "codex", "Codex Local", 0_u64),
        ("grok-local", "grok", "Grok Local", 0_u64),
    ] {
        db.execute(
            "INSERT INTO account_profiles VALUES (?1,?2,?3,'healthy','least_used',10.0,?4,0,0.0,0.0,0.0,?5)",
            rusqlite::params![id, harness, label, now + 5 * HOUR, now - 120_000],
        )
        .unwrap();
        let body = json!({
            "harness": harness,
            "profileId": id,
            "dataSource": "local_session_logs",
            "quotaStatus": "fresh",
            "quotaObservedAtMs": now - 60_000,
            "planType": "pro",
            "vendorUnitSummary": "Provider windows",
            "vendorLimits": [{"group": harness, "windowLabel": "5h", "usedPct": 12.0, "resetAtMs": now + 4 * HOUR}],
            "tokens1m": 0,
            "tokensPrev1m": 0,
            "tokens1h": stale_1h,
            "tokensPrev1h": 0,
            "tokens5h": stale_1h,
            "tokensPrev5h": 0,
            "tokens24h": stale_1h,
            "tokensPrev24h": 0,
            "tokens7d": stale_1h,
            "dailyBurn7d": [0, 0, 0, 0, 0, 0, stale_1h],
            "minuteBurn1h": vec![0; 60],
            "fiveHourAnalysis": {
                "input": stale_1h, "output": 0, "cacheRead": 0, "cacheWrite": 0, "reasoning": 0,
                "turns": usize::from(stale_1h > 0), "sessions": usize::from(stale_1h > 0),
                "estimatedApiUsd": 0.0, "cacheSavingsUsd": 0.0, "models": []
            },
            "burnTokensPerSec": 0.0,
            "burnVelocityTokensPerMin": 0.0,
            "estApiValue7dUsd": 0.0,
            "lastActivityAtMs": if stale_1h > 0 { json!(now - 180_000) } else { json!(null) },
            "observedAtMs": now - 30_000
        });
        db.execute(
            "INSERT INTO account_telemetry_cache VALUES (?1,?2,1,?3,?4)",
            rusqlite::params![id, harness, now - 30_000, body.to_string()],
        )
        .unwrap();
    }
    drop(db);

    // Write fresh live local transcripts (within the last 15 seconds) for all 4 providers.
    let recent = now - 15_000;

    // Antigravity
    let agy_dir = home.join(".gemini/antigravity-cli/brain/live-conv/.system_generated/logs");
    fs::create_dir_all(&agy_dir).unwrap();
    fs::write(
        agy_dir.join("transcript.jsonl"),
        format!(
            "{}\n",
            json!({
                "type": "PLANNER_RESPONSE",
                "created_at": iso_ms(recent),
                "model": "gemini-4-neon-high",
                "input_tokens": 1000,
                "output_tokens": 200,
                "cache_read_tokens": 300
            })
        ),
    )
    .unwrap();

    // Codex
    let cx_dir = home.join(".codex/sessions/2026/12/03");
    fs::create_dir_all(&cx_dir).unwrap();
    fs::write(
        cx_dir.join("rollout-live.jsonl"),
        format!(
            "{}\n{}\n",
            json!({"timestamp": iso_ms(recent - 1_000), "type": "turn_context", "payload": {"model": "gpt-6-astra"}}),
            json!({"timestamp": iso_ms(recent), "type": "event_msg", "payload": {"type": "token_count", "info": {"total_token_usage": {"input_tokens": 2000, "output_tokens": 400, "cached_input_tokens": 500, "reasoning_output_tokens": 100}}}})
        ),
    )
    .unwrap();

    // Claude
    let cl_dir = home.join(".claude/projects/live-proj");
    fs::create_dir_all(&cl_dir).unwrap();
    fs::write(
        cl_dir.join("live-session.jsonl"),
        format!(
            "{}\n",
            json!({
                "timestamp": iso_ms(recent),
                "sessionId": "live-s1",
                "message": {
                    "id": "m1",
                    "model": "claude-opus-5-5",
                    "usage": {
                        "input_tokens": 800,
                        "output_tokens": 150,
                        "cache_read_input_tokens": 500,
                        "cache_creation_input_tokens": 50
                    }
                }
            })
        ),
    )
    .unwrap();

    // Grok 2.0.7
    let gk_dir = home.join(".grok/agent-host/sessions/live-g1");
    fs::create_dir_all(&gk_dir).unwrap();
    fs::write(
        gk_dir.join("usage.json"),
        serde_json::to_vec(&json!({
            "sessionId": "live-g1",
            "updatedAt": iso_ms(recent),
            "turns": [{
                "turnId": "t1",
                "endedAt": iso_ms(recent),
                "inputTokens": 3000,
                "outputTokens": 300,
                "cachedReadTokens": 1000,
                "primaryModelId": "grok-4.7"
            }]
        }))
        .unwrap(),
    )
    .unwrap();

    let locs = Locations::new(home, config);
    // Test BOTH Standalone path (`read_independent`, published=false) AND Crew path (`read`, published=true).
    for (mode_name, snap) in [
        (
            "standalone (published=false)",
            Observer::default().read_independent(&locs, now).unwrap(),
        ),
        (
            "crew (published=true)",
            Observer::default().read(&locs, now).unwrap(),
        ),
    ] {
        assert_eq!(
            snap.metrics.tokens_1m,
            1500 + 2400 + 1500 + 3300,
            "{mode_name}: aggregate 1m tokens must reflect live local burn, never 0"
        );
        assert_eq!(
            snap.metrics.tokens_1h,
            1500 + 2400 + 1500 + 3300,
            "{mode_name}: aggregate 1h tokens must reflect live local burn"
        );
        for (harness, expected) in [
            ("antigravity", 1500_u64),
            ("codex", 2400_u64),
            ("claude", 1500_u64),
            ("grok", 3300_u64),
        ] {
            let p = snap
                .providers
                .iter()
                .find(|p| p.harness == harness)
                .unwrap_or_else(|| panic!("{mode_name}: missing provider {harness}"));
            assert_eq!(p.metrics.tokens_1m, expected, "{mode_name}: {harness} 1m");
            assert_eq!(p.metrics.tokens_1h, expected, "{mode_name}: {harness} 1h");
            assert_eq!(p.metrics.tokens_24h, expected, "{mode_name}: {harness} 24h");
        }
    }
}

#[test]
fn grok_dual_usage_json_and_updates_jsonl_in_same_dir_counts_once() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let config = home.join(".config/crew");
    fs::create_dir_all(&config).unwrap();
    let now = 1_796_317_200_000_i64;
    let recent = now - 30_000;

    // Session 1: dual-file Grok session containing BOTH usage.json AND updates.jsonl with identical turn counts.
    let dual_dir = home.join(".grok/sessions/proj/s-dual");
    fs::create_dir_all(&dual_dir).unwrap();
    fs::write(
        dual_dir.join("usage.json"),
        serde_json::to_vec(&json!({
            "sessionId": "s-dual",
            "updatedAt": iso_ms(recent),
            "turns": [{
                "turnId": "t1",
                "endedAt": iso_ms(recent),
                "inputTokens": 919_894,
                "outputTokens": 12_287,
                "cachedReadTokens": 855_552,
                "cacheCreationTokens": 0,
                "reasoningTokens": 0,
                "primaryModelId": "grok-4.7"
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        dual_dir.join("updates.jsonl"),
        format!(
            "{}\n",
            json!({
                "timestamp": recent / 1000,
                "timestamp_us": recent * 1000,
                "method": "_x.ai/session/update",
                "params": {
                    "sessionId": "s-dual",
                    "update": {
                        "sessionUpdate": "turn_completed",
                        "model": "grok-4.7",
                        "usage": {
                            "inputTokens": 919_894,
                            "outputTokens": 12_287,
                            "cachedReadTokens": 855_552,
                            "cacheCreationTokens": 0,
                            "reasoningTokens": 0
                        }
                    }
                }
            })
        ),
    )
    .unwrap();

    // Session 2: legacy Grok 1.x session with ONLY updates.jsonl (no sibling usage.json).
    let legacy_dir = home.join(".grok/sessions/proj/s-legacy");
    fs::create_dir_all(&legacy_dir).unwrap();
    fs::write(
        legacy_dir.join("updates.jsonl"),
        format!(
            "{}\n",
            json!({
                "timestamp": recent / 1000,
                "timestamp_us": recent * 1000,
                "method": "_x.ai/session/update",
                "params": {
                    "sessionId": "s-legacy",
                    "update": {
                        "sessionUpdate": "turn_completed",
                        "model": "grok-4.7",
                        "usage": {
                            "inputTokens": 10_000,
                            "outputTokens": 500,
                            "cachedReadTokens": 4_000,
                            "cacheCreationTokens": 0,
                            "reasoningTokens": 0
                        }
                    }
                }
            })
        ),
    )
    .unwrap();

    let locs = Locations::new(home, config);
    let snap = Observer::default().read_independent(&locs, now).unwrap();
    let grok = snap
        .providers
        .iter()
        .find(|p| p.harness == "grok")
        .expect("grok provider");
    // Expected: s-dual counted ONCE (919,894 + 12,287 = 932,181) + s-legacy (10,000 + 500 = 10,500) = 942,681.
    assert_eq!(grok.metrics.tokens_1h, 932_181 + 10_500);
    assert_eq!(grok.metrics.tokens_24h, 932_181 + 10_500);
}

#[cfg(unix)]
#[test]
fn claude_shared_projects_attributes_sessions_via_account_uuid_and_sessions_dir() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap().join("home");
    let config = home.join(".config/crew");
    fs::create_dir_all(&config).unwrap();
    let now = 1_796_317_200_000_i64; // 2026-12-03 UTC

    let native_root = home.join(".claude");
    let shared_projects = native_root.join("projects/p1");
    fs::create_dir_all(&shared_projects).unwrap();
    // Native Claude stores oauthAccount in $HOME/.claude.json while ~/.claude/.claude.json may lack it.
    fs::write(native_root.join(".claude.json"), "{}").unwrap();
    fs::write(
        home.join(".claude.json"),
        serde_json::to_vec(&json!({
            "oauthAccount": { "accountUuid": "uuid-local" }
        }))
        .unwrap(),
    )
    .unwrap();

    let work_root = home.join(".claude-work");
    fs::create_dir_all(work_root.join("sessions")).unwrap();
    symlink(native_root.join("projects"), work_root.join("projects")).unwrap();
    fs::write(
        work_root.join(".claude.json"),
        serde_json::to_vec(&json!({
            "oauthAccount": { "accountUuid": "uuid-work" }
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        work_root.join("sessions/42.json"),
        serde_json::to_vec(&json!({ "pid": 42, "sessionId": "s-by-sessions-dir" })).unwrap(),
    )
    .unwrap();

    // Two slots sharing the exact same oauthAccount.accountUuid MUST remain unattributed (fail-closed).
    let shared_a = home.join(".claude-shared-a");
    let shared_b = home.join(".claude-shared-b");
    for root in [&shared_a, &shared_b] {
        fs::create_dir_all(root).unwrap();
        symlink(native_root.join("projects"), root.join("projects")).unwrap();
        fs::write(
            root.join(".claude.json"),
            serde_json::to_vec(&json!({
                "oauthAccount": { "accountUuid": "uuid-shared" }
            }))
            .unwrap(),
        )
        .unwrap();
    }

    let ledger_path = config.join("ledger.db");
    let db = rusqlite::Connection::open(&ledger_path).unwrap();
    db.execute_batch(
        "CREATE TABLE account_profiles(
            profile_id TEXT, harness_type TEXT, slot_label TEXT, health_status TEXT,
            routing_strategy TEXT, quota_used_pct REAL, reset_at_ms INTEGER,
            total_tokens_consumed INTEGER, consumption_velocity_per_min REAL,
            est_api_value_usd REAL, total_vv_produced REAL, updated_at_ms INTEGER
        );",
    )
    .unwrap();
    for (id, label) in [
        ("claude-local", "Claude Native"),
        ("work", "Claude Work"),
        ("shared-a", "Claude Shared A"),
        ("shared-b", "Claude Shared B"),
    ] {
        db.execute(
            "INSERT INTO account_profiles VALUES (?1,'claude',?2,'healthy','least_used',10.0,?3,0,0.0,0.0,0.0,?4)",
            rusqlite::params![id, label, now + 5 * HOUR, now],
        )
        .unwrap();
    }
    drop(db);

    let recent = iso_ms(now - 5 * MINUTE);
    let cold = iso_ms(now - 15 * DAY);

    // 1. Header carries accountUuid (no usage field), followed by hot + cold usage lines.
    fs::write(
        shared_projects.join("s-local.jsonl"),
        format!(
            "{}\n{}\n{}\n",
            json!({"type":"system","sessionId":"s-local","accountUuid":"uuid-local"}),
            json!({"timestamp":recent,"sessionId":"s-local","message":{"id":"m-hot","model":"claude-opus-5-5","usage":{"input_tokens":1000,"output_tokens":200,"cache_read_input_tokens":300,"cache_creation_input_tokens":0}}}),
            json!({"timestamp":cold,"sessionId":"s-local","message":{"id":"m-cold","model":"claude-opus-5-5","usage":{"input_tokens":3000,"output_tokens":500,"cache_read_input_tokens":500,"cache_creation_input_tokens":0}}}),
        ),
    )
    .unwrap();

    // 2. Work session attributed via unique accountUuid.
    fs::write(
        shared_projects.join("s-work.jsonl"),
        format!(
            "{}\n",
            json!({"timestamp":recent,"sessionId":"s-work","accountUuid":"uuid-work","message":{"id":"m-work","model":"claude-sonnet-5-5","usage":{"input_tokens":2000,"output_tokens":500,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}),
        ),
    )
    .unwrap();

    // 3. Work session without accountUuid or history.jsonl, attributed via sessions/42.json.
    fs::write(
        shared_projects.join("s-by-sessions-dir.jsonl"),
        format!(
            "{}\n",
            json!({"timestamp":recent,"sessionId":"s-by-sessions-dir","message":{"id":"m-sess","model":"claude-sonnet-5-5","usage":{"input_tokens":700,"output_tokens":200,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}),
        ),
    )
    .unwrap();

    // 4. Shared UUID session — must never be guessed onto either shared-a or shared-b.
    fs::write(
        shared_projects.join("s-shared.jsonl"),
        format!(
            "{}\n",
            json!({"timestamp":recent,"sessionId":"s-shared","accountUuid":"uuid-shared","message":{"id":"m-shared","model":"claude-opus-5-5","usage":{"input_tokens":2500,"output_tokens":500,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}),
        ),
    )
    .unwrap();

    let locs = Locations::new(home, config);
    let snap = Observer::default().read_independent(&locs, now).unwrap();

    let acct = |key: &str| {
        snap.accounts
            .iter()
            .find(|a| a.key == key)
            .unwrap_or_else(|| panic!("missing account {key}"))
    };

    assert_eq!(acct("claude:claude-local").metrics.tokens_24h, 1_500);
    assert_eq!(
        acct("claude:claude-local")
            .metrics
            .window(trogdor::analytics::Timeframe::Days30)
            .tokens,
        5_500
    );
    assert!(
        acct("claude:claude-local")
            .metrics
            .minute_burn_24h
            .iter()
            .any(|&v| v > 0),
        "claude-local should populate 24h minute burn series"
    );

    assert_eq!(acct("claude:work").metrics.tokens_24h, 3_400);
    assert_eq!(acct("claude:shared-a").metrics.tokens_24h, 0);
    assert_eq!(acct("claude:shared-b").metrics.tokens_24h, 0);

    let claude = snap
        .providers
        .iter()
        .find(|p| p.harness == "claude")
        .expect("claude provider");
    assert_eq!(claude.metrics.tokens_24h, 1_500 + 2_500 + 900 + 3_000);
    assert_eq!(claude.unassigned_tokens_24h, 3_000);
}

#[cfg(unix)]
#[tokio::test]
async fn inactive_claude_accounts_attribute_hot_and_cold_stats_and_survive_zero_crew_telemetry() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap().join("home");
    let config = home.join(".config/crew");
    fs::create_dir_all(&config).unwrap();
    let now = crate::iso_ms(trogdor::now_ms());
    let _ = now;
    let now_ms = trogdor::now_ms();

    // 1. Native active Claude (~/.claude)
    let native_root = home.join(".claude");
    let native_projects = native_root.join("projects/proj-main");
    fs::create_dir_all(&native_projects).unwrap();
    fs::write(native_root.join(".claude.json"), "{}").unwrap();
    fs::write(
        home.join(".claude.json"),
        serde_json::to_vec(&json!({
            "oauthAccount": { "accountUuid": "uuid-local", "organizationName": "Local Org" }
        }))
        .unwrap(),
    )
    .unwrap();

    // 2. Inactive Crew Claude (~/.claude-fyc): own >7d cold logs + UUID-bound cached quota/resets
    //    AND hot + cold sessions inside ~/.claude/projects (NO symlink!).
    let fyc_root = home.join(".claude-fyc");
    let fyc_projects = fyc_root.join("projects/proj-fyc");
    fs::create_dir_all(&fyc_projects).unwrap();
    fs::write(
        fyc_root.join(".claude.json"),
        serde_json::to_vec(&json!({
            "oauthAccount": { "accountUuid": "uuid-fyc", "organizationName": "FYC Org" },
            "cachedUsageUtilization": {
                "accountUuid": "uuid-fyc",
                "fetchedAtMs": now_ms - 600_000,
                "utilization": {
                    "seven_day": { "utilization": 14.0, "resets_at": iso_ms(now_ms + 3 * DAY) },
                    "cedar_ember": {
                        "eligible": true,
                        "grants": [{
                            "id": "grant-fyc",
                            "label": "Weekly reset",
                            "resets_left": 2,
                            "paused": false,
                            "ends_at": iso_ms(now_ms + 14 * DAY)
                        }]
                    },
                    "extra_usage": { "is_enabled": true, "used_credits": 4.0, "monthly_limit": 50.0, "utilization": 8.0 }
                }
            }
        }))
        .unwrap(),
    )
    .unwrap();

    // 3. Inactive Claude under ~/.crew-homes/claude-reserve/.claude with .claude.json at slot home
    let reserve_home = home.join(".crew-homes/claude-reserve");
    let reserve_root = reserve_home.join(".claude");
    let reserve_projects = reserve_root.join("projects/proj-reserve");
    fs::create_dir_all(&reserve_projects).unwrap();
    fs::write(
        reserve_home.join(".claude.json"),
        serde_json::to_vec(&json!({
            "oauthAccount": { "accountUuid": "uuid-reserve", "organizationName": "Reserve Org" }
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        reserve_root.join(".claude.json"),
        serde_json::to_vec(&json!({
            "oauthAccount": { "accountUuid": "uuid-reserve", "organizationName": "Reserve Org" }
        }))
        .unwrap(),
    )
    .unwrap();

    // 4. Missing inactive Crew Claude (claude-iquint): directory does NOT exist on disk.

    // Write transcripts:
    let recent = iso_ms(now_ms - 10 * MINUTE);
    let cold_12d = iso_ms(now_ms - 12 * DAY);
    let cold_20d = iso_ms(now_ms - 20 * DAY);

    // Native project has:
    // - local's own hot session (1,000 tokens)
    // - fyc's hot session (2,500 tokens) + cold 12d session (4,000 tokens) tagged with uuid-fyc
    // - unregistered third-party session (9,000 hot + 7,000 cold) tagged with uuid-stranger
    fs::write(
        native_projects.join("s-local.jsonl"),
        format!(
            "{}\n{}\n",
            json!({"type":"system","sessionId":"s-local","accountUuid":"uuid-local"}),
            json!({"timestamp":recent,"sessionId":"s-local","message":{"id":"m-l1","model":"claude-opus-5-5","usage":{"input_tokens":800,"output_tokens":200,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}),
        ),
    )
    .unwrap();
    fs::write(
        native_projects.join("s-fyc-in-native.jsonl"),
        format!(
            "{}\n{}\n{}\n",
            json!({"type":"system","sessionId":"s-fyc-in-native","accountUuid":"uuid-fyc"}),
            json!({"timestamp":recent,"sessionId":"s-fyc-in-native","message":{"id":"m-f1","model":"claude-sonnet-5-5","usage":{"input_tokens":2000,"output_tokens":500,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}),
            json!({"timestamp":cold_12d,"sessionId":"s-fyc-in-native","message":{"id":"m-f2","model":"claude-sonnet-5-5","usage":{"input_tokens":3500,"output_tokens":500,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}),
        ),
    )
    .unwrap();
    fs::write(
        native_projects.join("s-stranger.jsonl"),
        format!(
            "{}\n{}\n{}\n",
            json!({"type":"system","sessionId":"s-stranger","accountUuid":"uuid-stranger"}),
            json!({"timestamp":recent,"sessionId":"s-stranger","message":{"id":"m-s1","model":"claude-opus-5-5","usage":{"input_tokens":8000,"output_tokens":1000,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}),
            json!({"timestamp":cold_12d,"sessionId":"s-stranger","message":{"id":"m-s2","model":"claude-opus-5-5","usage":{"input_tokens":6000,"output_tokens":1000,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}),
        ),
    )
    .unwrap();

    // fyc's own isolated directory has 20-day-old cold activity (3,000 tokens).
    fs::write(
        fyc_projects.join("s-fyc-own-cold.jsonl"),
        format!(
            "{}\n{}\n",
            json!({"type":"system","sessionId":"s-fyc-own-cold","accountUuid":"uuid-fyc"}),
            json!({"timestamp":cold_20d,"sessionId":"s-fyc-own-cold","message":{"id":"m-f3","model":"claude-sonnet-5-5","usage":{"input_tokens":2500,"output_tokens":500,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}),
        ),
    )
    .unwrap();

    // reserve's own isolated directory under .crew-homes has recent activity (1,800 tokens).
    fs::write(
        reserve_projects.join("s-reserve.jsonl"),
        format!(
            "{}\n{}\n",
            json!({"type":"system","sessionId":"s-reserve","accountUuid":"uuid-reserve"}),
            json!({"timestamp":recent,"sessionId":"s-reserve","message":{"id":"m-r1","model":"claude-opus-5-5","usage":{"input_tokens":1500,"output_tokens":300,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}),
        ),
    )
    .unwrap();

    // Seed Crew ledger.db with zeroed/auth_required telemetry for inactive accounts (exact production shape).
    let ledger_path = config.join("ledger.db");
    let db = rusqlite::Connection::open(&ledger_path).unwrap();
    db.execute_batch(
        "CREATE TABLE account_profiles(
            profile_id TEXT, harness_type TEXT, slot_label TEXT, health_status TEXT,
            routing_strategy TEXT, quota_used_pct REAL, reset_at_ms INTEGER,
            total_tokens_consumed INTEGER, consumption_velocity_per_min REAL,
            est_api_value_usd REAL, total_vv_produced REAL, updated_at_ms INTEGER
        );
        CREATE TABLE account_telemetry_cache(
            profile_id TEXT, harness_type TEXT, schema_version INTEGER,
            observed_at_ms INTEGER, body TEXT
        );",
    )
    .unwrap();
    let zero_body = |id: &str| {
        json!({
            "harness": "claude",
            "profileId": id,
            "dataSource": "crew_ledger",
            "vendorLimits": [],
            "quotaStatus": "auth_required",
            "quotaObservedAtMs": null,
            "vendorUnitSummary": "Local token logs (vendor % limit not exposed by CLI)",
            "planType": null,
            "tokens1m": 0, "tokensPrev1m": 0,
            "tokens1h": 0, "tokensPrev1h": 0,
            "tokens5h": 0, "tokensPrev5h": 0,
            "tokens24h": 0, "tokensPrev24h": 0,
            "tokens7d": 0,
            "dailyBurn7d": [0,0,0,0,0,0,0],
            "minuteBurn1h": vec![0u64; 60],
            "fiveHourAnalysis": {"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"reasoning":0,"turns":0,"sessions":0,"estimatedApiUsd":0.0,"cacheSavingsUsd":0.0,"models":[]},
            "burnTokensPerSec": 0.0,
            "burnVelocityTokensPerMin": 0.0,
            "estApiValue7dUsd": 0.0,
            "lastActivityAtMs": null,
            "observedAtMs": now_ms - 5_000
        })
        .to_string()
    };
    for (id, label) in [
        ("claude-local", "Claude Native"),
        ("claude-fyc", "Claude FYC"),
        ("claude-iquint", "Claude iQuint"),
        ("claude-reserve", "Claude Reserve"),
    ] {
        db.execute(
            "INSERT INTO account_profiles VALUES (?1,'claude',?2,'healthy','least_used',0.0,NULL,0,0.0,0.0,0.0,?3)",
            rusqlite::params![id, label, now_ms - 5_000],
        )
        .unwrap();
        db.execute(
            "INSERT INTO account_telemetry_cache VALUES (?1,'claude',1,?2,?3)",
            rusqlite::params![id, now_ms - 5_000, zero_body(id)],
        )
        .unwrap();
    }
    drop(db);

    let locs = Locations::new(home.clone(), config);
    let mut snap = Observer::default().read(&locs, now_ms).unwrap();

    let find = |s: &trogdor::crew::Snapshot, key: &str| {
        s.accounts
            .iter()
            .find(|a| a.key == key)
            .unwrap_or_else(|| panic!("missing account {key}"))
            .clone()
    };

    // Assert exact per-account stats attribution (no stealing by claude-local, no wiping by zero Crew telemetry!)
    let local = find(&snap, "claude:claude-local");
    assert_eq!(local.metrics.tokens_24h, 1_000);
    assert_eq!(
        local
            .metrics
            .window(trogdor::analytics::Timeframe::Days30)
            .tokens,
        1_000,
        "claude-local must NEVER steal fyc or stranger cold rollups from ~/.claude/projects"
    );

    let fyc = find(&snap, "claude:claude-fyc");
    assert_eq!(fyc.metrics.tokens_24h, 2_500);
    assert_eq!(
        fyc.metrics
            .window(trogdor::analytics::Timeframe::Days30)
            .tokens,
        2_500 + 4_000 + 3_000,
        "inactive claude-fyc must pull BOTH hot+cold sessions from ~/.claude/projects and its own ~/.claude-fyc/projects"
    );
    assert!(fyc.metrics.last_activity.is_some());

    let reserve = find(&snap, "claude:claude-reserve");
    assert_eq!(reserve.root, reserve_root);
    assert_eq!(reserve.metrics.tokens_24h, 1_800);

    // Missing inactive profile MUST keep its missing-directory diagnostic, never clobbered to auth_required!
    let iquint = find(&snap, "claude:claude-iquint");
    assert_eq!(iquint.health, "missing");
    assert!(
        iquint
            .quota_status
            .contains("Profile folder does not exist"),
        "missing profile quota_status was clobbered: {}",
        iquint.quota_status
    );

    // Provider totals still account for ALL Claude tokens including unregistered stranger.
    let claude_prov = snap
        .providers
        .iter()
        .find(|p| p.harness == "claude")
        .unwrap();
    assert_eq!(
        claude_prov.metrics.tokens_24h,
        1_000 + 2_500 + 9_000 + 1_800
    );
    assert_eq!(claude_prov.unassigned_tokens_24h, 9_000);

    // Running quota Collector with only_key="claude:claude-iquint" strictly updates ONLY iquint
    // (marking missing iquint with SOURCE so desktop merge_quotas propagates it without mutating fyc).
    let mut collector = Collector::default();
    collector
        .refresh_with_options(
            &mut snap,
            &home,
            &Default::default(),
            RefreshOptions {
                allow_native_fallback: true,
                only_key: Some("claude:claude-iquint"),
                force: true,
                ..Default::default()
            },
        )
        .await;
    assert!(
        find(&snap, "claude:claude-fyc").limits.is_empty(),
        "targeted only_key refresh must not mutate unrelated accounts"
    );
    let iquint_after = find(&snap, "claude:claude-iquint");
    assert!(trogdor::quota::is_trogdor_source(
        &iquint_after.vendor_source
    ));
    assert!(
        iquint_after
            .quota_status
            .contains("Profile folder does not exist")
    );

    // Refreshing fyc directly (with a local non-live credential stub so tests never touch live Keychain/CLI)
    // recovers fyc's cached windows + reset_credits + extra_usage from its `.claude.json`.
    fs::write(fyc_root.join(".credentials.json"), "invalid").unwrap();
    collector
        .refresh_with_options(
            &mut snap,
            &home,
            &Default::default(),
            RefreshOptions {
                allow_native_fallback: true,
                only_key: Some("claude:claude-fyc"),
                force: true,
                ..Default::default()
            },
        )
        .await;
    let fyc_after = find(&snap, "claude:claude-fyc");
    assert_eq!(fyc_after.limits.len(), 1);
    assert_eq!(fyc_after.limits[0].used_pct, 14.0);
    assert!(fyc_after.limits[0].unconfirmed);
    assert_eq!(
        fyc_after.reset_credits.as_ref().map(|r| r.available_count),
        Some(2),
        "native Claude cache fallback must preserve cedar_ember reset_credits"
    );
    assert!(fyc_after.extra_usage.as_ref().is_some_and(|e| e.is_enabled));
}

#[cfg(unix)]
#[test]
fn private_inactive_claude_accounts_scan_direct_and_nested_projects_with_uuid_attribution() {
    let dir = tempfile::tempdir().unwrap();
    let store = trogdor::store::Store::open(dir.path()).unwrap();
    let now = 1_796_400_000_000_i64;
    let recent = iso_ms(now - 5 * MINUTE);

    for id in ["claude-a", "claude-b"] {
        store.add(Provider::Claude, id, None).unwrap();
        store.mark_authenticated(id).unwrap();
    }

    // claude-a uses direct CLAUDE_CONFIG_DIR layout (profiles/claude-a/projects/)
    let root_a = dir.path().join("profiles/claude-a");
    fs::create_dir_all(root_a.join("projects/p1")).unwrap();
    fs::write(
        root_a.join(".claude.json"),
        serde_json::to_vec(&json!({
            "oauthAccount": { "accountUuid": "priv-a", "organizationName": "Org A" }
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        root_a.join("projects/p1/s-a.jsonl"),
        format!(
            "{}\n",
            json!({"timestamp":recent,"sessionId":"s-a","accountUuid":"priv-a","message":{"id":"ma1","model":"claude-opus-5-5","usage":{"input_tokens":1200,"output_tokens":300,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}),
        ),
    )
    .unwrap();

    // claude-b uses overridden-HOME nested layout (profiles/claude-b/.claude/projects/)
    let root_b = dir.path().join("profiles/claude-b");
    fs::create_dir_all(root_b.join(".claude/projects/p2")).unwrap();
    fs::write(
        root_b.join(".claude/.claude.json"),
        serde_json::to_vec(&json!({
            "oauthAccount": { "accountUuid": "priv-b", "organizationName": "Org B" }
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        root_b.join(".claude/projects/p2/s-b.jsonl"),
        format!(
            "{}\n",
            json!({"timestamp":recent,"sessionId":"s-b","accountUuid":"priv-b","message":{"id":"mb1","model":"claude-sonnet-5-5","usage":{"input_tokens":2200,"output_tokens":400,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}),
        ),
    )
    .unwrap();

    let snap = Observer::default().standalone(&store, now).unwrap();
    let a = snap.accounts.iter().find(|x| x.id == "claude-a").unwrap();
    let b = snap.accounts.iter().find(|x| x.id == "claude-b").unwrap();
    assert_eq!(a.metrics.tokens_24h, 1_500);
    assert_eq!(a.account_uuid.as_deref(), Some("priv-a"));
    assert_eq!(a.account_org.as_deref(), Some("Org A"));
    assert_eq!(b.metrics.tokens_24h, 2_600);
    assert_eq!(b.account_uuid.as_deref(), Some("priv-b"));
    assert_eq!(b.account_org.as_deref(), Some("Org B"));
}

#[cfg(unix)]
#[test]
fn inactive_claude_account_in_shared_projects_is_not_starved_past_512_files() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap().join("home");
    let config = home.join(".config/crew");
    fs::create_dir_all(&config).unwrap();
    let now_ms = trogdor::now_ms();

    let native_root = home.join(".claude");
    let native_projects = native_root.join("projects/busy");
    fs::create_dir_all(&native_projects).unwrap();
    fs::write(native_root.join(".claude.json"), "{}").unwrap();
    fs::write(
        home.join(".claude.json"),
        r#"{"oauthAccount":{"accountUuid":"uuid-local"}}"#,
    )
    .unwrap();

    let fyc_root = home.join(".claude-fyc");
    fs::create_dir_all(&fyc_root).unwrap();
    fs::write(
        fyc_root.join(".claude.json"),
        r#"{"oauthAccount":{"accountUuid":"uuid-fyc"}}"#,
    )
    .unwrap();

    // Older inactive fyc session written first (will rank > 600th newest by mtime).
    let fyc_ts = iso_ms(now_ms - 4 * DAY);
    fs::write(
        native_projects.join("s-fyc-older.jsonl"),
        format!(
            "{}\n{}\n",
            json!({"type":"system","sessionId":"s-fyc-older","accountUuid":"uuid-fyc"}),
            json!({"timestamp":fyc_ts,"sessionId":"s-fyc-older","message":{"id":"m-fyc","model":"claude-sonnet-5-5","usage":{"input_tokens":5000,"output_tokens":1000,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}),
        ),
    )
    .unwrap();

    std::thread::sleep(std::time::Duration::from_millis(20));
    let recent_ts = iso_ms(now_ms - 10 * MINUTE);
    for i in 0..600 {
        fs::write(
            native_projects.join(format!("s-local-{i:04}.jsonl")),
            format!(
                "{}\n{}\n",
                json!({"type":"system","sessionId":format!("s-local-{i:04}"),"accountUuid":"uuid-local"}),
                json!({"timestamp":recent_ts,"sessionId":format!("s-local-{i:04}"),"message":{"id":format!("m-l-{i}"),"model":"claude-opus-5-5","usage":{"input_tokens":100,"output_tokens":20,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}),
            ),
        )
        .unwrap();
    }

    let ledger_path = config.join("ledger.db");
    let db = rusqlite::Connection::open(&ledger_path).unwrap();
    db.execute_batch(
        "CREATE TABLE account_profiles(
            profile_id TEXT, harness_type TEXT, slot_label TEXT, health_status TEXT,
            routing_strategy TEXT, quota_used_pct REAL, reset_at_ms INTEGER,
            total_tokens_consumed INTEGER, consumption_velocity_per_min REAL,
            est_api_value_usd REAL, total_vv_produced REAL, updated_at_ms INTEGER
        );",
    )
    .unwrap();
    for (id, label) in [
        ("claude-local", "Claude Local"),
        ("claude-fyc", "Claude FYC"),
    ] {
        db.execute(
            "INSERT INTO account_profiles VALUES (?1,'claude',?2,'healthy','least_used',0.0,NULL,0,0.0,0.0,0.0,?3)",
            rusqlite::params![id, label, now_ms],
        )
        .unwrap();
    }
    drop(db);

    let locs = Locations::new(home, config);
    let snap = Observer::default().read_independent(&locs, now_ms).unwrap();
    let fyc = snap
        .accounts
        .iter()
        .find(|a| a.key == "claude:claude-fyc")
        .unwrap();
    assert_eq!(
        fyc.metrics.tokens_7d, 6_000,
        "inactive claude-fyc sitting behind 600 newer sibling files in ~/.claude/projects must still be scanned"
    );
    assert_eq!(fyc.coverage, "Shared local logs");
}
