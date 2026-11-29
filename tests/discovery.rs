use rusqlite::Connection;
use std::{fs, path::Path};
use trogdor::{discovery, model::*, provider, store::Store};

fn ledger(home: &Path, directory: &Path) -> Connection {
    fs::create_dir_all(directory).unwrap();
    fs::create_dir_all(home.join(".codex-work")).unwrap();
    fs::write(
        home.join(".codex-work/auth.json"),
        br#"{"tokens":{"access_token":"fixture-secret-never-report"}}"#,
    )
    .unwrap();
    let c = Connection::open(directory.join("ledger.db")).unwrap();
    c.execute_batch("CREATE TABLE account_profiles(profile_id TEXT,harness_type TEXT,health_status TEXT,routing_strategy TEXT,quota_used_pct REAL,reset_at_ms INTEGER);
        INSERT INTO account_profiles VALUES('work','codex','healthy','round_robin',42,NULL);").unwrap();
    c
}
#[test]
fn import_is_private_idempotent_and_does_not_authorize_cached_quota() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().canonicalize().unwrap();
    let cfg = home.join(".config/crew");
    let db = ledger(&home, &cfg);
    fs::write(
        home.join(".codex-work/config.toml"),
        "do-not-import executable configuration",
    )
    .unwrap();
    fs::create_dir_all(cfg.join("active-accounts")).unwrap();
    fs::write(
        cfg.join("active-accounts/state.json"),
        r#"{"codex":"work"}"#,
    )
    .unwrap();
    let scan = discovery::scan(&home, &cfg).unwrap();
    assert_eq!(scan.accounts.len(), 1);
    assert!(scan.accounts[0].active_preference);
    let report = serde_json::to_string(&scan).unwrap();
    assert!(!report.contains("fixture-secret"));
    assert!(!report.contains("config.toml"));
    let s = Store::open(home.join("trogdor")).unwrap();
    let r = discovery::import(&s, &home, &cfg, "crew:codex:work", None, None).unwrap();
    assert!(r.credentials_copied);
    assert!(!r.already_imported);
    let profile = s.root.join("profiles").join(&r.account);
    assert_eq!(
        fs::read(profile.join("auth.json")).unwrap(),
        fs::read(home.join(".codex-work/auth.json")).unwrap()
    );
    assert!(!profile.join("config.toml").exists());
    assert_eq!(s.policy().unwrap().strategy, Strategy::RoundRobin);
    assert!(s.preview(Provider::Codex, None, trogdor::now_ms()).is_err());
    assert!(
        discovery::import(&s, &home, &cfg, "crew:codex:work", None, None)
            .unwrap()
            .already_imported
    );
    assert_eq!(s.accounts().unwrap().len(), 1);
    let count: i32 = db
        .query_row("SELECT COUNT(*) FROM account_profiles", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(profile.join("auth.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}
#[test]
fn detects_desktop_registry_and_preserves_disabled_state() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().canonicalize().unwrap();
    let desktop = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/com.openasocket.crew")
    } else if cfg!(windows) {
        home.join("AppData/Local/com.openasocket.crew")
    } else {
        home.join(".local/share/com.openasocket.crew")
    };
    let c = ledger(&home, &desktop);
    c.execute("UPDATE account_profiles SET health_status='disabled'", [])
        .unwrap();
    let cfg = home.join(".config/crew");
    let s = Store::open(home.join("trogdor")).unwrap();
    let r = discovery::import(&s, &home, &cfg, "crew:codex:work", None, None).unwrap();
    assert!(!s.account(&r.account).unwrap().enabled);
}
#[test]
fn broken_registry_falls_back_to_native_discovery_without_executing_templates() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().canonicalize().unwrap();
    let cfg = home.join(".config/crew");
    let c = ledger(&home, &cfg);
    c.execute("UPDATE account_profiles SET profile_id='../escape'", [])
        .unwrap();
    let report = discovery::scan(&home, &cfg).unwrap();
    assert!(!report.notices.is_empty());
    assert_eq!(report.accounts.len(), 1);
    assert_eq!(report.accounts[0].key, "profile:codex:work");
    let s = Store::open(home.join("trogdor")).unwrap();
    assert!(discovery::import(&s, &home, &cfg, "crew:codex:../escape", None, None).is_err());
    assert!(
        discovery::import(
            &s,
            &home,
            &cfg,
            "profile:codex:work",
            Some("../escape"),
            None
        )
        .is_err()
    );
    assert!(s.accounts().unwrap().is_empty());
}
#[test]
fn malformed_credentials_and_name_collisions_never_overwrite_profiles() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().canonicalize().unwrap();
    let cfg = home.join(".config/crew");
    let _c = ledger(&home, &cfg);
    let s = Store::open(home.join("trogdor")).unwrap();
    s.add(Provider::Codex, "taken", None).unwrap();
    assert!(discovery::import(&s, &home, &cfg, "crew:codex:work", Some("taken"), None).is_err());
    fs::write(home.join(".codex-work/auth.json"), b"[false]").unwrap();
    assert!(discovery::import(&s, &home, &cfg, "crew:codex:work", None, None).is_err());
    assert_eq!(s.accounts().unwrap().len(), 1);
    fs::write(
        home.join(".codex-work/auth.json"),
        vec![b' '; 1024 * 1024 + 1],
    )
    .unwrap();
    assert!(discovery::import(&s, &home, &cfg, "crew:codex:work", None, None).is_err());
}
#[cfg(unix)]
#[test]
fn credentials_and_unexpected_profile_aliases_cannot_escape() {
    use std::os::unix::fs::symlink;
    let d = tempfile::tempdir().unwrap();
    let home = d.path().canonicalize().unwrap();
    let cfg = home.join(".config/crew");
    let _c = ledger(&home, &cfg);
    let s = Store::open(home.join("trogdor")).unwrap();
    fs::rename(home.join(".codex-work/auth.json"), home.join("secret.json")).unwrap();
    symlink(home.join("secret.json"), home.join(".codex-work/auth.json")).unwrap();
    assert!(discovery::import(&s, &home, &cfg, "crew:codex:work", None, None).is_err());
    fs::create_dir_all(home.join("private")).unwrap();
    fs::write(home.join("private/.credentials.json"), b"{}").unwrap();
    symlink(home.join("private"), home.join(".claude")).unwrap();
    assert!(
        !discovery::scan(&home, &cfg)
            .unwrap()
            .accounts
            .iter()
            .any(|a| a.provider == Provider::Claude)
    );
}
#[test]
fn concurrent_imports_create_one_profile() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().canonicalize().unwrap();
    let cfg = home.join(".config/crew");
    let _c = ledger(&home, &cfg);
    let s = Store::open(home.join("trogdor")).unwrap();
    let mut joins = vec![];
    for _ in 0..4 {
        let (s, h, c) = (s.clone(), home.clone(), cfg.clone());
        joins.push(std::thread::spawn(move || {
            discovery::import(&s, &h, &c, "crew:codex:work", None, None).unwrap()
        }));
    }
    assert_eq!(
        joins
            .into_iter()
            .map(|j| j.join().unwrap())
            .filter(|r| !r.already_imported)
            .count(),
        1
    );
    assert_eq!(s.accounts().unwrap().len(), 1);
}
#[test]
fn imported_usage_never_resets_a_daily_budget_to_zero() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    let now = trogdor::now_ms();
    let baseline = provider::ImportUsage {
        expires_at_ms: now + 1000,
        tokens: 900,
        complete: true,
    };
    fs::write(
        root.join("imported-usage.json"),
        serde_json::to_vec(&baseline).unwrap(),
    )
    .unwrap();
    let mut usage = provider::Usage {
        tokens_24h: 100,
        tokens_5m: 0,
        complete: true,
    };
    provider::apply_import_usage(&root, &mut usage, now);
    assert_eq!(usage.tokens_24h, 1000);
    assert!(usage.complete);
    let mut usage = provider::Usage {
        tokens_24h: 100,
        tokens_5m: 0,
        complete: true,
    };
    provider::apply_import_usage(&root, &mut usage, now + 2000);
    assert_eq!(usage.tokens_24h, 100);
    fs::write(root.join("imported-usage.json"), b"broken").unwrap();
    provider::apply_import_usage(&root, &mut usage, now);
    assert!(!usage.complete);
}

#[test]
fn source_aliases_do_not_duplicate_accounts_and_failed_imports_clean_staging() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().canonicalize().unwrap();
    let cfg = home.join(".config/crew");
    let _c = ledger(&home, &cfg);
    let s = Store::open(home.join("trogdor")).unwrap();
    let first = discovery::import(&s, &home, &cfg, "crew:codex:work", None, None).unwrap();
    let second = discovery::import(
        &s,
        &home,
        &home.join("other-config"),
        "profile:codex:work",
        Some("duplicate"),
        None,
    )
    .unwrap();
    assert!(second.already_imported);
    assert_eq!(first.account, second.account);
    fs::create_dir_all(home.join(".codex-other")).unwrap();
    fs::write(home.join(".codex-other/auth.json"), b"{}").unwrap();
    assert!(
        discovery::import(
            &s,
            &home,
            &cfg,
            "profile:codex:other",
            Some(&first.account),
            None
        )
        .is_err()
    );
    assert!(!fs::read_dir(s.root.join("profiles")).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".import-")
    }));
}
#[tokio::test]
async fn imported_claude_credentials_need_native_sign_in_confirmation() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().canonicalize().unwrap();
    fs::create_dir(home.join(".claude")).unwrap();
    fs::write(home.join(".claude/.credentials.json"), b"{}").unwrap();
    let s = Store::open(home.join("trogdor")).unwrap();
    let r = discovery::import(
        &s,
        &home,
        &home.join(".config/crew"),
        "profile:claude:local",
        None,
        Some(10000),
    )
    .unwrap();
    let a = s.account(&r.account).unwrap();
    assert!(!a.authenticated);
    assert!(
        !provider::observe(s.root.clone(), a, trogdor::now_ms())
            .await
            .quota_complete
    );
}

#[test]
fn antigravity_import_uses_private_home_and_only_copies_selected_file_credentials() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().canonicalize().unwrap().join("home");
    let root = home.join(".gemini/antigravity-cli");
    std::fs::create_dir_all(&root).unwrap();
    let credential = root.join("antigravity-oauth-token");
    std::fs::write(&credential, r#"{"access_token":"fixture-only"}"#).unwrap();
    std::fs::write(
        root.join("settings.json"),
        r#"{"untrusted":"not imported"}"#,
    )
    .unwrap();
    let config = home.join(".config/crew");
    let report = trogdor::discovery::scan(&home, &config).unwrap();
    assert!(
        report
            .accounts
            .iter()
            .any(|a| a.key == "profile:antigravity:local")
    );
    let store =
        trogdor::store::Store::open(d.path().canonicalize().unwrap().join("state")).unwrap();
    trogdor::discovery::import(
        &store,
        &home,
        &config,
        "profile:antigravity:local",
        Some("agy"),
        None,
    )
    .unwrap();
    let dest = store.root.join("profiles/agy/.gemini/antigravity-cli");
    assert_eq!(
        std::fs::read(dest.join("antigravity-oauth-token")).unwrap(),
        std::fs::read(&credential).unwrap()
    );
    assert!(!dest.join("settings.json").exists());
    assert!(!store.account("agy").unwrap().authenticated);
}
