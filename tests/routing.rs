use std::{
    sync::{Arc, Barrier},
    thread,
};
use trogdor::{model::*, store::Store};
const NOW: i64 = 1_800_000_000_000;
fn observation(primary: f64, weekly: f64) -> Observation {
    Observation {
        observed_at_ms: NOW,
        source: "test".into(),
        windows: vec![
            QuotaWindow {
                key: "five-hour".into(),
                label: "5 hours".into(),
                used_pct: primary,
                resets_at_ms: Some(NOW + 60000),
            },
            QuotaWindow {
                key: "weekly".into(),
                label: "Week".into(),
                used_pct: weekly,
                resets_at_ms: Some(NOW + 60000),
            },
        ],
        tokens_24h: 0,
        tokens_per_minute: 0.,
        usage_complete: true,
        quota_complete: true,
        note: None,
    }
}
fn setup() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let s = Store::open(root).unwrap();
    s.add(Provider::Codex, "first", None).unwrap();
    s.add(Provider::Codex, "second", None).unwrap();
    (dir, s)
}
#[test]
fn tightening_a_budget_keeps_known_limits_and_invalidates_automatic_routing() {
    let (_dir, s) = setup();
    let mut o = observation(20., 30.);
    o.tokens_24h = 1000;
    s.observe("first", &o).unwrap();
    s.set_budget("first", 500).unwrap();
    assert_eq!(s.account("first").unwrap().daily_token_limit, Some(500));
    assert!(s.select(Provider::Codex, Some("first"), true, NOW).is_err());
    s.set_budget("first", 10000).unwrap();
    assert!(s.preview(Provider::Codex, None, NOW).is_err());
    assert!(s.set_budget("first", 0).is_err());
    assert_eq!(s.account("first").unwrap().daily_token_limit, Some(10000));
}
#[test]
fn concurrent_policy_edits_preserve_unrelated_windows() {
    let (_dir, store) = setup();
    let barrier = Arc::new(Barrier::new(8));
    let jobs: Vec<_> = (0..8)
        .map(|i| {
            let store = store.clone();
            let barrier = barrier.clone();
            thread::spawn(move || {
                barrier.wait();
                store
                    .update_policy(|policy| {
                        // Widen the overlap: a read outside the transaction would lose edits.
                        thread::sleep(std::time::Duration::from_millis(15));
                        policy
                            .window_thresholds
                            .insert(format!("window-{i}"), 70.0 + i as f64);
                        Ok(())
                    })
                    .unwrap();
            })
        })
        .collect();
    for job in jobs {
        job.join().unwrap();
    }
    let policy = store.policy().unwrap();
    for i in 0..8 {
        assert_eq!(
            policy.window_thresholds.get(&format!("window-{i}")),
            Some(&(70.0 + i as f64))
        );
    }
}

#[test]
fn late_refresh_recomputes_daily_pressure_against_current_budget() {
    let (_d, s) = setup();
    s.set_budget("first", 1_000_000).unwrap();
    let mut old = observation(10., 10.);
    old.tokens_24h = 50_000;
    old.windows.push(QuotaWindow {
        key: "local-daily".into(),
        label: "Old budget".into(),
        used_pct: 5.,
        resets_at_ms: None,
    });
    s.observe("first", &old).unwrap();
    s.set_budget("first", 10_000).unwrap();
    old.observed_at_ms = NOW + 1000;
    s.observe("first", &old).unwrap();
    assert!(
        s.select(Provider::Codex, Some("first"), true, NOW + 1000)
            .is_err()
    );
    let snapshot = s.snapshot(NOW + 1000).unwrap();
    let a = snapshot
        .accounts
        .iter()
        .find(|a| a.account.id == "first")
        .unwrap();
    assert_eq!(a.readiness, Readiness::Limited);
    assert_eq!(
        a.observation
            .as_ref()
            .unwrap()
            .windows
            .iter()
            .find(|w| w.key == "local-daily")
            .unwrap()
            .used_pct,
        100.
    );
}
#[test]
fn local_refresh_cannot_clear_unexpired_imported_provider_limit() {
    let (_d, s) = setup();
    s.add(Provider::Claude, "imported", Some(100_000)).unwrap();
    let mut cached = Observation::unknown(NOW, "Imported cooldown");
    cached.windows.push(QuotaWindow {
        key: "crew-cached".into(),
        label: "Crew cached allowance".into(),
        used_pct: 100.,
        resets_at_ms: Some(NOW + 60_000),
    });
    s.observe("imported", &cached).unwrap();
    let fresh = Observation {
        observed_at_ms: NOW + 1000,
        source: "local_session_logs".into(),
        windows: vec![],
        tokens_24h: 0,
        tokens_per_minute: 0.,
        usage_complete: true,
        quota_complete: true,
        note: None,
    };
    s.observe("imported", &fresh).unwrap();
    assert!(
        s.select(Provider::Claude, Some("imported"), true, NOW + 1000)
            .is_err()
    );
}
#[test]
fn ordinary_add_does_not_adopt_an_orphaned_import_directory() {
    let (_d, s) = setup();
    let root = s.root.join("profiles/orphan");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("auth.json"), b"fixture credential").unwrap();
    assert!(s.add(Provider::Claude, "orphan", None).is_err());
    assert!(s.account("orphan").is_err());
    assert_eq!(
        std::fs::read(root.join("auth.json")).unwrap(),
        b"fixture credential"
    );
}
#[test]
fn invalid_policy_edit_rolls_back_every_field() {
    let (_dir, store) = setup();
    assert!(
        store
            .update_policy(|p| {
                p.paused = true;
                p.threshold_pct = 101.0;
                Ok(())
            })
            .is_err()
    );
    let policy = store.policy().unwrap();
    assert!(!policy.paused);
    assert_eq!(policy.threshold_pct, 90.0);
}
#[test]
fn weekly_window_and_override_bind_selection() {
    let (_d, s) = setup();
    s.observe("first", &observation(4., 92.)).unwrap();
    s.observe("second", &observation(50., 60.)).unwrap();
    assert_eq!(
        s.select(Provider::Codex, None, false, NOW).unwrap().0.id,
        "second"
    );
    let mut p = s.policy().unwrap();
    p.window_thresholds.insert("weekly".into(), 55.);
    s.set_policy(&p).unwrap();
    assert!(s.select(Provider::Codex, None, false, NOW).is_err());
    assert!(
        s.select(Provider::Codex, Some("first"), false, NOW)
            .is_err()
    );
}
#[test]
fn stale_unknown_and_passed_reset_never_auto_route() {
    let (_d, s) = setup();
    assert!(s.select(Provider::Codex, None, true, NOW).is_err());
    assert!(s.select(Provider::Codex, Some("first"), true, NOW).is_ok());
    s.observe("first", &observation(10., 20.)).unwrap();
    assert!(s.select(Provider::Codex, None, true, NOW + 60001).is_err());
    let mut o = observation(10., 20.);
    o.observed_at_ms = NOW + 6000;
    s.observe("first", &o).unwrap();
    assert!(s.select(Provider::Codex, None, true, NOW).is_err());
}
#[test]
fn stale_known_limit_cannot_be_overridden() {
    let (_d, s) = setup();
    s.observe("first", &observation(95., 5.)).unwrap();
    assert!(
        s.select(Provider::Codex, Some("first"), true, NOW + 1_000_000)
            .is_err()
    );
}
#[test]
fn failed_refresh_retains_limits_and_late_refresh_cannot_regress() {
    let (_d, s) = setup();
    s.observe("first", &observation(95., 5.)).unwrap();
    s.observe("first", &Observation::unknown(NOW + 1, "timeout"))
        .unwrap();
    assert!(
        s.select(Provider::Codex, Some("first"), true, NOW + 2)
            .is_err()
    );
    s.observe("first", &observation(1., 1.)).unwrap();
    assert!(
        s.select(Provider::Codex, Some("first"), true, NOW + 2)
            .is_err()
    );
    let mut recovered = observation(1., 1.);
    recovered.observed_at_ms = NOW + 3;
    s.observe("first", &recovered).unwrap();
    assert!(s.select(Provider::Codex, None, true, NOW + 3).is_ok());
}
#[test]
fn surviving_child_can_restore_expired_accounting() {
    let (_d, s) = setup();
    s.observe("first", &observation(10., 10.)).unwrap();
    let (a, lease) = s.select(Provider::Codex, None, true, NOW).unwrap();
    s.select(Provider::Codex, None, true, NOW + 15001).unwrap();
    s.renew_or_restore(&lease.unwrap(), &a.id, NOW + 15002)
        .unwrap();
    assert_eq!(s.snapshot(NOW + 15002).unwrap().accounts[0].sessions, 2);
}
#[test]
fn missing_required_quota_or_scan_blocks_even_with_budget_window() {
    let (_d, s) = setup();
    let mut o = observation(5., 5.);
    o.quota_complete = false;
    s.observe("first", &o).unwrap();
    assert!(s.select(Provider::Codex, None, true, NOW).is_err());
}
#[test]
fn preview_does_not_select_or_audit_or_reserve() {
    let (_d, s) = setup();
    s.observe("first", &observation(5., 5.)).unwrap();
    assert_eq!(s.preview(Provider::Codex, None, NOW).unwrap().id, "first");
    let snap = s.snapshot(NOW).unwrap();
    assert!(snap.events.is_empty());
    assert!(snap.accounts.iter().all(|a| !a.active && a.sessions == 0));
}
#[test]
fn concurrent_round_robin_enforces_global_session_cap() {
    let (_d, s) = setup();
    for id in ["first", "second"] {
        s.observe(id, &observation(20., 20.)).unwrap();
    }
    let mut p = s.policy().unwrap();
    p.strategy = Strategy::RoundRobin;
    s.set_policy(&p).unwrap();
    let barrier = Arc::new(Barrier::new(24));
    let jobs: Vec<_> = (0..24)
        .map(|_| {
            let s = s.clone();
            let b = barrier.clone();
            thread::spawn(move || {
                b.wait();
                s.select(Provider::Codex, None, true, NOW)
            })
        })
        .collect();
    let results: Vec<_> = jobs.into_iter().map(|j| j.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 20);
    let snap = s.snapshot(NOW).unwrap();
    assert_eq!(snap.accounts[0].sessions, 10);
    assert_eq!(snap.accounts[1].sessions, 10);
    assert!(s.select(Provider::Codex, None, true, NOW + 15001).is_ok());
}
#[test]
fn pinning_survives_selection_and_reconcile() {
    let (_d, s) = setup();
    for id in ["first", "second"] {
        s.observe(id, &observation(20., 20.)).unwrap();
    }
    let (a, lease) = s.select(Provider::Codex, Some("first"), true, NOW).unwrap();
    s.observe("first", &observation(99., 20.)).unwrap();
    s.reconcile(NOW).unwrap();
    assert_eq!(a.id, "first");
    let snap = s.snapshot(NOW).unwrap();
    assert!(snap.accounts[1].active);
    assert_eq!(snap.accounts[0].sessions, 1);
    s.release(&lease.unwrap()).unwrap();
    assert_eq!(s.snapshot(NOW).unwrap().accounts[0].sessions, 0);
}
#[test]
fn disable_and_pause_require_explicit_intent() {
    let (_d, s) = setup();
    s.observe("first", &observation(10., 10.)).unwrap();
    let mut p = s.policy().unwrap();
    p.paused = true;
    s.set_policy(&p).unwrap();
    assert!(s.select(Provider::Codex, None, true, NOW).is_err());
    assert!(s.select(Provider::Codex, Some("first"), true, NOW).is_ok());
    s.set_enabled("first", false).unwrap();
    assert!(s.select(Provider::Codex, Some("first"), true, NOW).is_err());
}
#[test]
fn malformed_observations_and_identifiers_fail() {
    for id in ["../x", "a/b", "a\\b", "con", "lpt1", "-x", "UPPER", "x\0y"] {
        assert!(validate_id(id).is_err(), "{id}");
    }
    let mut o = observation(10., 10.);
    o.windows[0].used_pct = f64::NAN;
    assert!(o.validate().is_err());
    let p = Policy {
        threshold_pct: f64::INFINITY,
        ..Default::default()
    };
    assert!(p.validate().is_err());
}
#[test]
fn manual_next_wins_once_then_strategy_resumes() {
    let (_d, s) = setup();
    s.observe("first", &observation(80., 20.)).unwrap();
    s.observe("second", &observation(10., 10.)).unwrap();
    let mut p = s.policy().unwrap();
    p.strategy = Strategy::LeastUsed;
    s.set_policy(&p).unwrap();
    s.select(Provider::Codex, Some("first"), false, NOW)
        .unwrap();
    assert_eq!(s.preview(Provider::Codex, None, NOW).unwrap().id, "first");
    assert_eq!(
        s.select(Provider::Codex, None, true, NOW).unwrap().0.id,
        "first"
    );
    assert_eq!(
        s.select(Provider::Codex, None, true, NOW).unwrap().0.id,
        "second"
    );
}
#[cfg(unix)]
#[test]
fn profile_and_database_symlinks_rejected() {
    use std::os::unix::fs::symlink;
    let (_d, s) = setup();
    let target = s.root.join("outside");
    std::fs::create_dir(&target).unwrap();
    symlink(&target, s.root.join("profiles/evil")).unwrap();
    assert!(s.add(Provider::Codex, "evil", None).is_err());
    let dir = s.root.join("bad-store");
    std::fs::create_dir(&dir).unwrap();
    symlink(s.root.join("state.sqlite3"), dir.join("state.sqlite3")).unwrap();
    assert!(Store::open(dir).is_err());
}

#[test]
fn client_rules_and_global_exclusions_are_enforced_at_reservation() {
    let (_dir, s) = setup();
    s.observe("first", &observation(20., 30.)).unwrap();
    s.observe("second", &observation(30., 40.)).unwrap();
    let policy = s.policy().unwrap();
    for client in [
        ClientKind::Maestro,
        ClientKind::NativeCli,
        ClientKind::NativeDesktop,
    ] {
        assert_eq!(
            policy.client_rule(client, Provider::Codex).targets,
            vec![Provider::Codex]
        );
    }
    let before = serde_json::to_value(s.snapshot(NOW).unwrap()).unwrap();
    let candidate = s.preview(Provider::Codex, None, NOW).unwrap();
    assert_eq!(
        before,
        serde_json::to_value(s.snapshot(NOW).unwrap()).unwrap()
    );
    s.update_policy(|p| {
        p.clients.entry(ClientKind::NativeCli).or_default().insert(
            Provider::Codex,
            ClientRule {
                targets: vec![],
                confirm: true,
            },
        );
        Ok(())
    })
    .unwrap();
    assert!(
        s.select_client(Provider::Codex, None, ClientKind::NativeCli, false, NOW)
            .is_err()
    );
    assert!(
        s.reserve_preview(Provider::Codex, &candidate.id, &policy, NOW)
            .is_err()
    );
    let policy = s.policy().unwrap();
    s.set_enabled(&candidate.id, false).unwrap();
    assert!(
        s.reserve_preview(Provider::Codex, &candidate.id, &policy, NOW)
            .is_err()
    );
    assert!(
        s.snapshot(NOW)
            .unwrap()
            .accounts
            .iter()
            .all(|a| a.sessions == 0)
    );
    s.update_policy(|p| {
        p.excluded_providers = Provider::ALL.to_vec();
        Ok(())
    })
    .unwrap();
    assert!(s.preview(Provider::Codex, None, NOW).is_err());
    assert!(
        s.select(Provider::Codex, Some("second"), true, NOW)
            .is_err()
    );
    let before = serde_json::to_value(s.snapshot(NOW).unwrap()).unwrap();
    s.reconcile(NOW).unwrap();
    assert_eq!(
        before,
        serde_json::to_value(s.snapshot(NOW).unwrap()).unwrap()
    );
    let reopened = Store::open(&s.root).unwrap();
    assert!(
        Provider::ALL
            .iter()
            .all(|p| !reopened.policy().unwrap().permits(*p))
    );
}

#[test]
fn per_provider_rotation_order_and_thresholds_govern_store_selection_and_skip_stale() {
    let (_dir, s) = setup();
    // `first` has lower usage (10%) than `second` (45%), yet pinning `second` first must win.
    s.observe("first", &observation(10., 15.)).unwrap();
    s.observe("second", &observation(45., 45.)).unwrap();
    s.update_policy(|p| {
        p.provider_policies.insert(
            RoutingProvider::Codex,
            ProviderRotationPolicy {
                account_order: vec!["private:codex:second".into(), "private:codex:first".into()],
                strategy: Strategy::LeastUsed,
                threshold_pct: 80.0,
                handoff: HandoffScope::SingleProviderOnly,
            },
        );
        Ok(())
    })
    .unwrap();
    assert_eq!(s.preview(Provider::Codex, None, NOW).unwrap().id, "second");

    // Once `second` hits the per-provider 80% threshold (even though global threshold is 90%),
    // readiness marks it Limited and selection cleanly advances to `first`.
    s.observe("second", &observation(82., 45.)).unwrap();
    let snap = s.snapshot(NOW).unwrap();
    let second_view = snap
        .accounts
        .iter()
        .find(|a| a.account.id == "second")
        .unwrap();
    assert_eq!(second_view.readiness, Readiness::Limited);
    assert_eq!(s.preview(Provider::Codex, None, NOW).unwrap().id, "first");

    // Stale pinned #1 account is skipped rather than authorized or stalling rotation.
    let mut stale_obs = observation(5., 5.);
    stale_obs.observed_at_ms = NOW - 600_000;
    s.observe("second", &stale_obs).unwrap();
    assert_eq!(s.preview(Provider::Codex, None, NOW).unwrap().id, "first");
}

#[test]
fn single_provider_and_multi_provider_handoff_chains_enforce_exhaustion_and_forward_order() {
    use trogdor::{
        handoff::{CandidateAccount, recommend_destination},
        harvest::Harness,
        usage::Limit,
    };

    let tmp = tempfile::tempdir().unwrap();
    let mk = |key: &str, id: &str, harness: Harness, used: f64, fresh: bool, sub: &str| {
        let root = tmp.path().join(sub);
        std::fs::create_dir_all(&root).unwrap();
        CandidateAccount {
            account_key: key.into(),
            account_id: id.into(),
            harness,
            label: id.into(),
            active: true,
            enabled: true,
            removed: false,
            cli_installed: true,
            health: "healthy".into(),
            limits: vec![Limit {
                label: "Weekly".into(),
                used_pct: used,
                reset_at: Some(NOW + 86_400_000),
                observed_at: if fresh { NOW - 10_000 } else { NOW - 600_000 },
                local_budget: false,
                unconfirmed: !fresh,
            }],
            standalone_readiness: None,
            env_home: root.clone(),
            config_root: root,
        }
    };

    let ag1 = mk(
        "crew:antigravity:ag1",
        "ag1",
        Harness::Antigravity,
        98.0,
        true,
        "ag1",
    );
    let ag2 = mk(
        "crew:antigravity:ag2",
        "ag2",
        Harness::Antigravity,
        40.0,
        true,
        "ag2",
    );
    let ag3 = mk(
        "crew:antigravity:ag3",
        "ag3",
        Harness::Antigravity,
        10.0,
        true,
        "ag3",
    );
    let cl1 = mk("crew:claude:cl1", "cl1", Harness::Claude, 98.0, true, "cl1");
    // Alias pointing to the exact same canonical config_root as cl1 (must NOT double-count!).
    let cl1_alias = mk(
        "private:claude:cl1",
        "cl1",
        Harness::Claude,
        98.0,
        true,
        "cl1",
    );
    let cl2 = mk("crew:claude:cl2", "cl2", Harness::Claude, 20.0, true, "cl2");
    let cl_stale = mk(
        "crew:claude:cl-stale",
        "cl-stale",
        Harness::Claude,
        5.0,
        false,
        "cl-stale",
    );
    let cx1 = mk("crew:codex:cx1", "cx1", Harness::Codex, 15.0, true, "cx1");
    let gk1 = mk("crew:grok:gk1", "gk1", Harness::Grok, 12.0, true, "gk1");

    // 1) Single-provider policy honors rotation order and blocks cross-provider transition.
    let mut single_policy = Policy::default();
    single_policy.provider_policies.insert(
        RoutingProvider::Antigravity,
        ProviderRotationPolicy {
            account_order: vec![
                "crew:antigravity:ag1".into(),
                "crew:antigravity:ag2".into(),
                "crew:antigravity:ag3".into(),
            ],
            strategy: Strategy::LeastUsed,
            threshold_pct: 90.0,
            handoff: HandoffScope::SingleProviderOnly,
        },
    );
    let dest = recommend_destination(
        &ag1.account_key,
        Some(&ag1.config_root),
        Harness::Antigravity,
        &[
            ag1.clone(),
            ag2.clone(),
            ag3.clone(),
            cx1.clone(),
            gk1.clone(),
        ],
        &single_policy,
        NOW,
    )
    .unwrap();
    assert_eq!(dest.account_key, "crew:antigravity:ag2");
    assert!(!dest.cross_harness);

    // Exhaust all AGY accounts -> single-provider MUST NOT cross to Codex/Grok!
    let ag2_full = mk(
        "crew:antigravity:ag2",
        "ag2",
        Harness::Antigravity,
        99.0,
        true,
        "ag2",
    );
    let err = recommend_destination(
        &ag1.account_key,
        Some(&ag1.config_root),
        Harness::Antigravity,
        &[ag1.clone(), ag2_full.clone(), cx1.clone(), gk1.clone()],
        &single_policy,
        NOW,
    )
    .unwrap_err();
    assert!(err.contains("Single-provider policy"), "{err}");

    // 2) Multi-provider cascade: AGY (All) -> Claude (Max 1) -> Codex (All) -> Grok (All).
    let mut cascade = Policy::default();
    cascade.multi_provider_policies.push(MultiProviderPolicy {
        id: "agy-cl-cx-gk".into(),
        name: "AGY → Claude → Codex → Grok".into(),
        stages: vec![
            ProviderStage {
                provider: RoutingProvider::Antigravity,
                exhaustion: ExhaustionRule::AllAccounts,
            },
            ProviderStage {
                provider: RoutingProvider::Claude,
                exhaustion: ExhaustionRule::MaxAccounts(1),
            },
            ProviderStage {
                provider: RoutingProvider::Codex,
                exhaustion: ExhaustionRule::AllAccounts,
            },
            ProviderStage {
                provider: RoutingProvider::Grok,
                exhaustion: ExhaustionRule::AllAccounts,
            },
        ],
        require_confirmation: true,
    });
    for p in RoutingProvider::ALL {
        cascade.provider_policies.insert(
            p,
            ProviderRotationPolicy {
                account_order: vec![],
                strategy: Strategy::LeastUsed,
                threshold_pct: 90.0,
                handoff: HandoffScope::MultiProvider {
                    policy_id: "agy-cl-cx-gk".into(),
                },
            },
        );
    }
    cascade.validate().unwrap();

    // All AGY exhausted -> transitions to Claude (cl2, skipping cl1 exhausted and cl_stale!).
    let d1 = recommend_destination(
        &ag1.account_key,
        Some(&ag1.config_root),
        Harness::Antigravity,
        &[
            ag1.clone(),
            ag2_full.clone(),
            cl1.clone(),
            cl2.clone(),
            cl_stale.clone(),
            cx1.clone(),
            gk1.clone(),
        ],
        &cascade,
        NOW,
    )
    .unwrap();
    assert_eq!(d1.harness, Harness::Claude);
    assert_eq!(d1.account_key, "crew:claude:cl2");
    assert!(d1.cross_harness);
    assert!(d1.requires_confirmation);

    // Claude stage has MaxAccounts(1): cl1 is exhausted -> even though cl2 is ready, Claude
    // advances directly to Codex!
    let d2 = recommend_destination(
        &cl1.account_key,
        Some(&cl1.config_root),
        Harness::Claude,
        &[cl1.clone(), cl2.clone(), cx1.clone(), gk1.clone()],
        &cascade,
        NOW,
    )
    .unwrap();
    assert_eq!(d2.harness, Harness::Codex);
    assert_eq!(d2.account_key, "crew:codex:cx1");

    // MaxAccounts(2) with crew: + private: aliases to the SAME canonical cl1 root counts as 1
    // exhausted account, NOT 2 -> stays on cl2!
    cascade.multi_provider_policies[0].stages[1].exhaustion = ExhaustionRule::MaxAccounts(2);
    let d_alias = recommend_destination(
        &cl1.account_key,
        Some(&cl1.config_root),
        Harness::Claude,
        &[cl1.clone(), cl1_alias.clone(), cl2.clone(), cx1.clone()],
        &cascade,
        NOW,
    )
    .unwrap();
    assert_eq!(d_alias.harness, Harness::Claude);
    assert_eq!(d_alias.account_key, "crew:claude:cl2");

    // Forward-only traversal: Codex exhausted while AGY has ready ag2 -> moves forward to Grok,
    // never cycling backward to AGY!
    let cx1_full = mk("crew:codex:cx1", "cx1", Harness::Codex, 99.0, true, "cx1");
    let d_forward = recommend_destination(
        &cx1_full.account_key,
        Some(&cx1_full.config_root),
        Harness::Codex,
        &[ag2.clone(), cx1_full.clone(), gk1.clone()],
        &cascade,
        NOW,
    )
    .unwrap();
    assert_eq!(d_forward.harness, Harness::Grok);
    assert_eq!(d_forward.account_key, "crew:grok:gk1");
}

#[test]
fn policy_validation_rejects_hostile_chains_and_atomic_delete_cleans_bound_providers() {
    // Legacy policy JSON omits new fields when empty and deserializes seamlessly.
    let default = Policy::default();
    let raw = serde_json::to_string(&default).unwrap();
    assert!(!raw.contains("provider_policies"));
    assert!(!raw.contains("multi_provider_policies"));
    assert_eq!(serde_json::from_str::<Policy>(&raw).unwrap(), default);

    // Invalid MaxAccounts(0) / MaxAccounts(21) / 1-stage / duplicate-provider / dangling ID / wrong-provider key.
    let make_valid = || {
        let mut p = Policy::default();
        p.multi_provider_policies.push(MultiProviderPolicy {
            id: "main-chain".into(),
            name: "Main Chain".into(),
            stages: vec![
                ProviderStage {
                    provider: RoutingProvider::Antigravity,
                    exhaustion: ExhaustionRule::AllAccounts,
                },
                ProviderStage {
                    provider: RoutingProvider::Grok,
                    exhaustion: ExhaustionRule::MaxAccounts(2),
                },
            ],
            require_confirmation: true,
        });
        p.provider_policies.insert(
            RoutingProvider::Antigravity,
            ProviderRotationPolicy {
                account_order: vec!["crew:antigravity:work".into()],
                strategy: Strategy::FillThenSwitch,
                threshold_pct: 90.0,
                handoff: HandoffScope::MultiProvider {
                    policy_id: "main-chain".into(),
                },
            },
        );
        p
    };
    make_valid().validate().unwrap();

    let mut zero_max = make_valid();
    zero_max.multi_provider_policies[0].stages[1].exhaustion = ExhaustionRule::MaxAccounts(0);
    assert!(zero_max.validate().is_err());

    let mut huge_max = make_valid();
    huge_max.multi_provider_policies[0].stages[1].exhaustion = ExhaustionRule::MaxAccounts(21);
    assert!(huge_max.validate().is_err());

    let mut one_stage = make_valid();
    one_stage.multi_provider_policies[0].stages.truncate(1);
    assert!(one_stage.validate().is_err());

    let mut dup_stage = make_valid();
    dup_stage.multi_provider_policies[0].stages[1].provider = RoutingProvider::Antigravity;
    assert!(dup_stage.validate().is_err());

    let mut wrong_key = make_valid();
    wrong_key
        .provider_policies
        .get_mut(&RoutingProvider::Antigravity)
        .unwrap()
        .account_order = vec!["crew:claude:wrong".into()];
    assert!(wrong_key.validate().is_err());

    let mut dangling = make_valid();
    dangling
        .provider_policies
        .get_mut(&RoutingProvider::Antigravity)
        .unwrap()
        .handoff = HandoffScope::MultiProvider {
        policy_id: "missing-chain".into(),
    };
    assert!(dangling.validate().is_err());

    // Atomic delete resets bound providers back to SingleProviderOnly and keeps policy valid.
    let mut del = make_valid();
    assert!(del.delete_multi_provider_policy("main-chain"));
    assert!(del.multi_provider_policies.is_empty());
    assert_eq!(
        del.provider_policies[&RoutingProvider::Antigravity].handoff,
        HandoffScope::SingleProviderOnly
    );
    del.validate().unwrap();
}

#[test]
fn hostile_policy_inputs_are_rejected_by_validation() {
    let base_chain = || MultiProviderPolicy {
        id: "chain-a".into(),
        name: "Chain A".into(),
        stages: vec![
            ProviderStage {
                provider: RoutingProvider::Antigravity,
                exhaustion: ExhaustionRule::AllAccounts,
            },
            ProviderStage {
                provider: RoutingProvider::Claude,
                exhaustion: ExhaustionRule::MaxAccounts(2),
            },
        ],
        require_confirmation: true,
    };

    // Control char in chain name rejected.
    let mut ctrl_name = Policy::default();
    let mut ch = base_chain();
    ch.name = "Chain\nInjected".into();
    ctrl_name.multi_provider_policies.push(ch);
    assert!(ctrl_name.validate().is_err());

    // Whitespace-padded oversized chain name rejected even if trimmed is short.
    let mut padded_name = Policy::default();
    let mut ch = base_chain();
    ch.name = format!("{}Chain{}", " ".repeat(30), " ".repeat(30));
    padded_name.multi_provider_policies.push(ch);
    assert!(padded_name.validate().is_err());

    // Control char & path-traversal-like ID in account_order rejected.
    let mut bad_order = Policy::default();
    bad_order.provider_policies.insert(
        RoutingProvider::Claude,
        ProviderRotationPolicy {
            account_order: vec!["crew:claude:..".into()],
            ..ProviderRotationPolicy::default()
        },
    );
    assert!(bad_order.validate().is_err());

    let mut ctrl_order = Policy::default();
    ctrl_order.provider_policies.insert(
        RoutingProvider::Claude,
        ProviderRotationPolicy {
            account_order: vec!["crew:claude:work\x00evil".into()],
            ..ProviderRotationPolicy::default()
        },
    );
    assert!(ctrl_order.validate().is_err());

    // More than 16 multi-provider chains rejected.
    let mut too_many_chains = Policy::default();
    for i in 0..17 {
        let mut ch = base_chain();
        ch.id = format!("chain-{i}");
        ch.name = format!("Chain {i}");
        too_many_chains.multi_provider_policies.push(ch);
    }
    assert!(too_many_chains.validate().is_err());

    // Duplicate chain ID rejected.
    let mut dup_id = Policy::default();
    dup_id.multi_provider_policies.push(base_chain());
    dup_id.multi_provider_policies.push(base_chain());
    assert!(dup_id.validate().is_err());

    // More than 20 ordered accounts per provider rejected.
    let mut too_many_accounts = Policy::default();
    too_many_accounts.provider_policies.insert(
        RoutingProvider::Antigravity,
        ProviderRotationPolicy {
            account_order: (0..21).map(|i| format!("crew:antigravity:a{i}")).collect(),
            ..ProviderRotationPolicy::default()
        },
    );
    assert!(too_many_accounts.validate().is_err());
}

fn mk_handoff_candidate(
    tmp: &std::path::Path,
    key: &str,
    harness: trogdor::harvest::Harness,
    used: f64,
    fresh: bool,
    now: i64,
) -> trogdor::handoff::CandidateAccount {
    let id = key.rsplit(':').next().unwrap_or(key);
    let root = tmp.join(format!("{}-{id}", harness.as_str()));
    std::fs::create_dir_all(&root).unwrap();
    trogdor::handoff::CandidateAccount {
        account_key: key.into(),
        account_id: id.into(),
        harness,
        label: id.into(),
        active: true,
        enabled: true,
        removed: false,
        cli_installed: true,
        health: "healthy".into(),
        limits: vec![trogdor::usage::Limit {
            label: "Weekly".into(),
            used_pct: used,
            reset_at: Some(now + 86_400_000),
            observed_at: if fresh { now - 10_000 } else { now - 600_000 },
            local_budget: false,
            unconfirmed: !fresh,
        }],
        standalone_readiness: None,
        env_home: root.clone(),
        config_root: root,
    }
}

#[test]
fn global_excluded_provider_is_skipped_in_multi_provider_chain() {
    use trogdor::{handoff::recommend_destination, harvest::Harness};

    let tmp = tempfile::tempdir().unwrap();
    let mut policy = Policy {
        excluded_providers: vec![Provider::Claude],
        ..Default::default()
    };
    policy.multi_provider_policies.push(MultiProviderPolicy {
        id: "agy-claude-codex".into(),
        name: "AGY -> Claude -> Codex".into(),
        stages: vec![
            ProviderStage {
                provider: RoutingProvider::Antigravity,
                exhaustion: ExhaustionRule::AllAccounts,
            },
            ProviderStage {
                provider: RoutingProvider::Claude,
                exhaustion: ExhaustionRule::AllAccounts,
            },
            ProviderStage {
                provider: RoutingProvider::Codex,
                exhaustion: ExhaustionRule::AllAccounts,
            },
        ],
        require_confirmation: true,
    });
    policy.provider_policies.insert(
        RoutingProvider::Antigravity,
        ProviderRotationPolicy {
            account_order: Vec::new(),
            strategy: Strategy::FillThenSwitch,
            threshold_pct: 90.0,
            handoff: HandoffScope::MultiProvider {
                policy_id: "agy-claude-codex".into(),
            },
        },
    );
    policy.validate().unwrap();

    let candidates = vec![
        mk_handoff_candidate(
            tmp.path(),
            "crew:antigravity:a1",
            Harness::Antigravity,
            100.0,
            true,
            NOW,
        ),
        mk_handoff_candidate(
            tmp.path(),
            "crew:claude:c1",
            Harness::Claude,
            5.0,
            true,
            NOW,
        ),
        mk_handoff_candidate(tmp.path(), "crew:codex:x1", Harness::Codex, 12.0, true, NOW),
    ];
    let rec = recommend_destination(
        &candidates[0].account_key,
        Some(&candidates[0].config_root),
        Harness::Antigravity,
        &candidates,
        &policy,
        NOW,
    )
    .expect("should skip globally excluded Claude and escalate to Codex");
    assert_eq!(rec.account_key, "crew:codex:x1");
    assert_eq!(rec.harness, Harness::Codex);
}

#[test]
fn healthy_or_stale_source_does_not_count_toward_max_accounts_escalation() {
    use trogdor::{handoff::recommend_destination, harvest::Harness};

    let tmp = tempfile::tempdir().unwrap();
    let mut policy = Policy::default();
    policy.multi_provider_policies.push(MultiProviderPolicy {
        id: "agy-1-to-claude".into(),
        name: "1 AGY -> Claude".into(),
        stages: vec![
            ProviderStage {
                provider: RoutingProvider::Antigravity,
                exhaustion: ExhaustionRule::MaxAccounts(1),
            },
            ProviderStage {
                provider: RoutingProvider::Claude,
                exhaustion: ExhaustionRule::AllAccounts,
            },
        ],
        require_confirmation: true,
    });
    policy.provider_policies.insert(
        RoutingProvider::Antigravity,
        ProviderRotationPolicy {
            account_order: Vec::new(),
            strategy: Strategy::FillThenSwitch,
            threshold_pct: 90.0,
            handoff: HandoffScope::MultiProvider {
                policy_id: "agy-1-to-claude".into(),
            },
        },
    );
    policy.validate().unwrap();

    // Healthy source (40% used) must NOT count as exhausted -> stay within Antigravity.
    let healthy_candidates = vec![
        mk_handoff_candidate(
            tmp.path(),
            "crew:antigravity:a1",
            Harness::Antigravity,
            40.0,
            true,
            NOW,
        ),
        mk_handoff_candidate(
            tmp.path(),
            "crew:antigravity:a2",
            Harness::Antigravity,
            20.0,
            true,
            NOW,
        ),
        mk_handoff_candidate(
            tmp.path(),
            "crew:claude:c1",
            Harness::Claude,
            10.0,
            true,
            NOW,
        ),
    ];
    let rec_healthy = recommend_destination(
        &healthy_candidates[0].account_key,
        Some(&healthy_candidates[0].config_root),
        Harness::Antigravity,
        &healthy_candidates,
        &policy,
        NOW,
    )
    .expect("healthy source must pick same-provider sibling");
    assert_eq!(rec_healthy.account_key, "crew:antigravity:a2");
    assert!(!rec_healthy.cross_harness);

    // Stale source must NOT count as exhausted either -> stay within Antigravity.
    let stale_candidates = vec![
        mk_handoff_candidate(
            tmp.path(),
            "crew:antigravity:a1",
            Harness::Antigravity,
            100.0,
            false,
            NOW,
        ),
        mk_handoff_candidate(
            tmp.path(),
            "crew:antigravity:a2",
            Harness::Antigravity,
            20.0,
            true,
            NOW,
        ),
        mk_handoff_candidate(
            tmp.path(),
            "crew:claude:c1",
            Harness::Claude,
            10.0,
            true,
            NOW,
        ),
    ];
    let rec_stale = recommend_destination(
        &stale_candidates[0].account_key,
        Some(&stale_candidates[0].config_root),
        Harness::Antigravity,
        &stale_candidates,
        &policy,
        NOW,
    )
    .expect("stale source must not trigger MaxAccounts(1) cross-provider escalation");
    assert_eq!(rec_stale.account_key, "crew:antigravity:a2");
    assert!(!rec_stale.cross_harness);

    // Confirmed exhausted source (100% fresh) satisfies MaxAccounts(1) -> escalates to Claude.
    let exhausted_candidates = vec![
        mk_handoff_candidate(
            tmp.path(),
            "crew:antigravity:a1",
            Harness::Antigravity,
            100.0,
            true,
            NOW,
        ),
        mk_handoff_candidate(
            tmp.path(),
            "crew:antigravity:a2",
            Harness::Antigravity,
            20.0,
            true,
            NOW,
        ),
        mk_handoff_candidate(
            tmp.path(),
            "crew:claude:c1",
            Harness::Claude,
            10.0,
            true,
            NOW,
        ),
    ];
    let rec_exhausted = recommend_destination(
        &exhausted_candidates[0].account_key,
        Some(&exhausted_candidates[0].config_root),
        Harness::Antigravity,
        &exhausted_candidates,
        &policy,
        NOW,
    )
    .expect("confirmed exhausted source should satisfy MaxAccounts(1) and escalate");
    assert_eq!(rec_exhausted.account_key, "crew:claude:c1");
    assert!(rec_exhausted.cross_harness);
}

#[test]
fn legacy_provider_order_not_bypassed_by_unrelated_provider_policy() {
    use trogdor::{handoff::recommend_destination, harvest::Harness};

    let tmp = tempfile::tempdir().unwrap();
    let mut policy = Policy {
        provider_order: vec![Provider::Codex],
        ..Default::default()
    };
    // Configure an unrelated Antigravity single-provider rotation policy.
    policy.provider_policies.insert(
        RoutingProvider::Antigravity,
        ProviderRotationPolicy {
            account_order: Vec::new(),
            strategy: Strategy::FillThenSwitch,
            threshold_pct: 90.0,
            handoff: HandoffScope::SingleProviderOnly,
        },
    );
    policy.validate().unwrap();

    let candidates = vec![
        mk_handoff_candidate(
            tmp.path(),
            "crew:codex:x1",
            Harness::Codex,
            100.0,
            true,
            NOW,
        ),
        mk_handoff_candidate(
            tmp.path(),
            "crew:claude:c1",
            Harness::Claude,
            5.0,
            true,
            NOW,
        ),
        mk_handoff_candidate(tmp.path(), "crew:grok:g1", Harness::Grok, 5.0, true, NOW),
        mk_handoff_candidate(
            tmp.path(),
            "crew:antigravity:a1",
            Harness::Antigravity,
            5.0,
            true,
            NOW,
        ),
    ];
    // Claude, Grok, and Antigravity are all excluded from legacy provider_order=[Codex];
    // Codex has no provider_policies entry so legacy provider_order must remain enforced.
    assert!(
        recommend_destination(
            &candidates[0].account_key,
            Some(&candidates[0].config_root),
            Harness::Codex,
            &candidates,
            &policy,
            NOW,
        )
        .is_err()
    );
}

#[test]
fn atomic_store_policy_update_preserves_unrelated_fields() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let store = Store::open(root).unwrap();

    // Seed unrelated fields + chain + two provider policies.
    store
        .update_policy(|p| {
            p.paused = true;
            p.window_thresholds.insert("weekly".into(), 82.0);
            p.multi_provider_policies.push(MultiProviderPolicy {
                id: "chain-a".into(),
                name: "Chain A".into(),
                stages: vec![
                    ProviderStage {
                        provider: RoutingProvider::Antigravity,
                        exhaustion: ExhaustionRule::AllAccounts,
                    },
                    ProviderStage {
                        provider: RoutingProvider::Claude,
                        exhaustion: ExhaustionRule::AllAccounts,
                    },
                ],
                require_confirmation: true,
            });
            p.provider_policies.insert(
                RoutingProvider::Antigravity,
                ProviderRotationPolicy {
                    account_order: vec!["crew:antigravity:a1".into()],
                    strategy: Strategy::LeastUsed,
                    threshold_pct: 88.0,
                    handoff: HandoffScope::MultiProvider {
                        policy_id: "chain-a".into(),
                    },
                },
            );
            p.provider_policies.insert(
                RoutingProvider::Claude,
                ProviderRotationPolicy {
                    account_order: vec!["crew:claude:c1".into()],
                    strategy: Strategy::RoundRobin,
                    threshold_pct: 77.0,
                    handoff: HandoffScope::SingleProviderOnly,
                },
            );
            Ok(())
        })
        .unwrap();

    // Field-scoped atomic delete of chain-a must preserve paused, window_thresholds, and Claude.
    let saved = store
        .update_policy(|p| {
            p.delete_multi_provider_policy("chain-a");
            Ok(())
        })
        .unwrap();

    assert!(saved.paused);
    assert_eq!(saved.window_thresholds.get("weekly"), Some(&82.0));
    assert!(saved.multi_provider_policies.is_empty());
    assert_eq!(
        saved.provider_policies[&RoutingProvider::Antigravity].handoff,
        HandoffScope::SingleProviderOnly
    );
    assert_eq!(
        saved.provider_policies[&RoutingProvider::Claude].threshold_pct,
        77.0
    );
    assert_eq!(
        saved.provider_policies[&RoutingProvider::Claude].strategy,
        Strategy::RoundRobin
    );
}
