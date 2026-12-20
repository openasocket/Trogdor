use trogdor::{model::*, now_ms, store::Store};
fn ready(s: &Store, id: &str) {
    s.observe(
        id,
        &Observation {
            observed_at_ms: now_ms(),
            source: "fixture".into(),
            windows: vec![QuotaWindow {
                key: "weekly".into(),
                label: "Weekly".into(),
                used_pct: 1.,
                resets_at_ms: None,
            }],
            tokens_24h: 0,
            tokens_per_minute: 0.,
            usage_complete: true,
            quota_complete: true,
            note: None,
        },
    )
    .unwrap();
}
#[test]
fn removal_survives_refresh_restart_and_preserves_live_lease_credentials_and_history() {
    let d = tempfile::tempdir().unwrap();
    let _kc_guard = trogdor::profiles::IsolatedKeychainGuard::new(d.path());
    let root = d.path().canonicalize().unwrap();
    let s = Store::open(&root).unwrap();
    s.add(Provider::Antigravity, "work", None).unwrap();
    ready(&s, "work");
    let marker = root.join("profiles/work/keep.txt");
    std::fs::write(&marker, "credential fixture").unwrap();
    let selected = s
        .select(Provider::Antigravity, Some("work"), true, now_ms())
        .unwrap();
    s.remove_account("private:antigravity:work").unwrap();
    ready(&s, "work"); // A quota operation started before removal may finish safely.
    let s = Store::open(&root).unwrap();
    assert!(s.accounts().unwrap().is_empty());
    assert!(
        s.select(Provider::Antigravity, Some("work"), true, now_ms())
            .is_err()
    );
    assert!(
        s.select(Provider::Antigravity, None, true, now_ms())
            .is_err()
    );
    s.renew_or_restore(selected.1.as_deref().unwrap(), "work", now_ms())
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(marker).unwrap(),
        "credential fixture"
    );
    s.restore_account("private:antigravity:work").unwrap();
    assert!(!s.account("work").unwrap().enabled);
    s.set_enabled("work", true).unwrap();
    s.restore_account("private:antigravity:work").unwrap();
    assert!(s.account("work").unwrap().enabled); // Repeated restore must not disable a live account.
    assert!(
        s.select(Provider::Antigravity, None, false, now_ms())
            .is_ok()
    );
}
#[test]
fn observed_removal_is_local_reversible_and_rejects_hostile_keys() {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(d.path().canonicalize().unwrap()).unwrap();
    for key in ["crew:antigravity:local", "openrouter"] {
        s.remove_account(key).unwrap();
        assert!(s.removed_accounts().unwrap().contains(key));
        s.restore_account(key).unwrap();
    }
    for key in [
        "../escape",
        "private:codex:../x",
        "crew:unknown:local",
        "crew:codex:x';DROP TABLE accounts;--",
        "openrouter:x",
    ] {
        assert!(s.remove_account(key).is_err());
    }
    assert!(s.removed_accounts().unwrap().is_empty());
}

#[test]
fn restore_account_enforces_20_cap_and_row_existence_in_single_transaction() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    let s = Store::open(&root).unwrap();

    for i in 0..20 {
        s.add(Provider::Codex, &format!("acct-{i:02}"), None)
            .unwrap();
    }
    s.remove_account("private:codex:acct-00").unwrap();
    assert_eq!(s.accounts().unwrap().len(), 19);

    // Fill the 20th slot with a new account; restoring acct-00 must fail closed inside the tx.
    s.add(Provider::Codex, "acct-20", None).unwrap();
    assert_eq!(s.accounts().unwrap().len(), 20);
    let cap_err = s
        .restore_account("private:codex:acct-00")
        .unwrap_err()
        .to_string();
    assert!(cap_err.contains("20 active profiles maximum"), "{cap_err}");
    assert!(
        s.removed_accounts()
            .unwrap()
            .contains("private:codex:acct-00"),
        "failed restore must keep removed_accounts intact"
    );

    // Works under non-WAL rollback journal mode too (proving single-connection transaction isolation).
    let conn = rusqlite::Connection::open(root.join("state.sqlite3")).unwrap();
    let _: String = conn
        .query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))
        .unwrap();
    // Orphan removed_accounts entry whose row in `accounts` is missing must fail closed with updated == 1 check.
    conn.execute(
        "INSERT INTO removed_accounts VALUES ('private:codex:ghost-acct')",
        [],
    )
    .unwrap();
    drop(conn);

    let ghost_err = s
        .restore_account("private:codex:ghost-acct")
        .unwrap_err()
        .to_string();
    assert!(
        ghost_err.contains("Account no longer exists"),
        "{ghost_err}"
    );
    assert!(
        s.removed_accounts()
            .unwrap()
            .contains("private:codex:ghost-acct")
    );

    // Remove acct-20 so active count drops to 19; restoring acct-00 now succeeds under DELETE journal mode.
    s.remove_account("private:codex:acct-20").unwrap();
    s.restore_account("private:codex:acct-00").unwrap();
    assert!(!s.account("acct-00").unwrap().enabled);
    assert_eq!(s.accounts().unwrap().len(), 20);
}
