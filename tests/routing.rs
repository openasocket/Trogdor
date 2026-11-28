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
