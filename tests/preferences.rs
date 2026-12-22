use trogdor::{
    model::{DesktopPreferences, DesktopTheme},
    store::Store,
};
#[test]
fn routing_mode_is_durable_bounded_and_independent_of_late_appearance_saves() {
    use trogdor::model::RoutingMode;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    assert_eq!(store.routing_mode().unwrap(), None);
    let earlier_appearance = store.desktop_preferences().unwrap();
    for mode in [RoutingMode::Standalone, RoutingMode::Crew] {
        store.save_routing_mode(mode).unwrap();
        store.save_desktop_preferences(&earlier_appearance).unwrap();
        assert_eq!(
            Store::open(dir.path()).unwrap().routing_mode().unwrap(),
            Some(mode)
        );
    }
    let db = rusqlite::Connection::open(dir.path().join("state.sqlite3")).unwrap();
    for raw in [
        "\"typo\"".to_string(),
        "\"crew\"".repeat(1000),
        "null".into(),
    ] {
        db.execute(
            "UPDATE metadata SET value=?1 WHERE name='routing-mode'",
            [raw],
        )
        .unwrap();
        assert!(store.routing_mode().is_err());
    }
}
#[test]
fn appearance_persists_without_changing_routing_policy() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let policy = serde_json::to_value(store.policy().unwrap()).unwrap();
    assert_eq!(
        store.desktop_preferences().unwrap().theme,
        DesktopTheme::Graphite
    );
    for theme in DesktopTheme::ALL {
        store
            .save_desktop_preferences(&DesktopPreferences {
                theme,
                motion: false,
                ..Default::default()
            })
            .unwrap();
        let saved = Store::open(dir.path())
            .unwrap()
            .desktop_preferences()
            .unwrap();
        assert_eq!(saved.theme, theme);
        assert!(!saved.motion);
        assert_eq!(
            serde_json::to_value(store.policy().unwrap()).unwrap(),
            policy
        );
    }
}
#[test]
fn invalid_or_oversized_appearance_data_is_not_silently_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let db = rusqlite::Connection::open(dir.path().join("state.sqlite3")).unwrap();
    for value in [
        r#"{"theme":"../../custom","motion":true}"#.to_string(),
        "x".repeat(5000),
    ] {
        db.execute(
            "INSERT OR REPLACE INTO metadata VALUES('desktop-preferences',?1)",
            [value],
        )
        .unwrap();
        assert!(store.desktop_preferences().is_err());
    }
    store
        .save_desktop_preferences(&DesktopPreferences::default())
        .unwrap();
    assert_eq!(
        store.desktop_preferences().unwrap().theme,
        DesktopTheme::Graphite
    );
}

#[test]
fn music_preferences_migrate_and_remain_separate_from_routing() {
    use trogdor::model::MusicTrack;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let db = rusqlite::Connection::open(dir.path().join("state.sqlite3")).unwrap();
    db.execute(
        "INSERT OR REPLACE INTO metadata VALUES('desktop-preferences',?1)",
        [r#"{"theme":"paper","motion":false}"#],
    )
    .unwrap();
    let mut preferences = store.desktop_preferences().unwrap();
    assert!(preferences.music.enabled);
    assert_eq!(preferences.music.track, MusicTrack::BurnishedGrove);
    preferences.music.enabled = false;
    preferences.music.track = MusicTrack::DragonOfTheBuildForge;
    preferences.music.volume = 37;
    store.save_desktop_preferences(&preferences).unwrap();
    assert_eq!(
        store.desktop_preferences().unwrap().music,
        preferences.music
    );
    preferences.music.volume = 101;
    assert!(store.save_desktop_preferences(&preferences).is_err());
    assert_eq!(store.desktop_preferences().unwrap().music.volume, 37);
}

#[test]
fn fire_stage_validation_migration_and_saved_intensity() {
    use trogdor::model::FirePreferences;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let mut prefs = store.desktop_preferences().unwrap();
    assert!(prefs.menu_bar);
    assert_eq!(prefs.fire.intensity(25_000.), 1.);
    prefs.fire = FirePreferences {
        thresholds: [100, 500, 1000, 2000],
    };
    prefs.menu_bar = false;
    store.save_desktop_preferences(&prefs).unwrap();
    let saved = Store::open(dir.path())
        .unwrap()
        .desktop_preferences()
        .unwrap();
    assert_eq!(saved.fire, prefs.fire);
    assert!(!saved.menu_bar);
    assert_eq!(saved.fire.intensity(0.), 0.);
    assert_eq!(saved.fire.intensity(f64::NAN), 0.);
    assert_eq!(saved.fire.intensity(100.), 0.25);
    assert_eq!(saved.fire.intensity(2000.), 1.);
    for invalid in [
        [0, 1, 2, 3],
        [10, 10, 20, 30],
        [30, 20, 10, 40],
        [1, 2, 3, 10_000_001],
    ] {
        prefs.fire.thresholds = invalid;
        assert!(store.save_desktop_preferences(&prefs).is_err());
    }
    assert_eq!(store.desktop_preferences().unwrap().fire, saved.fire);
}

#[test]
fn provider_refresh_rates_migrate_persist_and_reject_hostile_values_atomically() {
    use trogdor::refresh::{PROVIDERS, Rate};
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let db = rusqlite::Connection::open(dir.path().join("state.sqlite3")).unwrap();
    db.execute(
        "INSERT OR REPLACE INTO metadata VALUES('desktop-preferences',?1)",
        [r#"{"theme":"paper","motion":false}"#],
    )
    .unwrap();
    let mut prefs = store.desktop_preferences().unwrap();
    let policy = store.policy().unwrap();
    assert_eq!(prefs.refresh.get("openrouter").quota_secs, 60);
    for provider in PROVIDERS {
        prefs.refresh.0.insert(
            provider.into(),
            Rate {
                usage_secs: if provider == "codex" { 1 } else { 30 },
                quota_secs: 600,
            },
        );
    }
    store.save_desktop_preferences(&prefs).unwrap();
    let saved = Store::open(dir.path())
        .unwrap()
        .desktop_preferences()
        .unwrap();
    assert_eq!(saved.refresh, prefs.refresh);
    assert_eq!(saved.refresh.tick_secs(), 1);
    assert_eq!(store.policy().unwrap(), policy);
    for (provider, rate) in [
        (
            "claude",
            Rate {
                usage_secs: 0,
                quota_secs: 45,
            },
        ),
        (
            "codex",
            Rate {
                usage_secs: 3601,
                quota_secs: 45,
            },
        ),
        (
            "antigravity",
            Rate {
                usage_secs: 5,
                quota_secs: 14,
            },
        ),
        (
            "openrouter",
            Rate {
                usage_secs: 5,
                quota_secs: 59,
            },
        ),
        (
            "openrouter",
            Rate {
                usage_secs: 5,
                quota_secs: 86_401,
            },
        ),
        (
            "../unknown",
            Rate {
                usage_secs: 5,
                quota_secs: 60,
            },
        ),
    ] {
        let mut invalid = saved.clone();
        invalid.refresh.0.insert(provider.into(), rate);
        assert!(store.save_desktop_preferences(&invalid).is_err());
        assert_eq!(store.desktop_preferences().unwrap().refresh, saved.refresh);
    }
    for rates in [
        r#"{"codex":{"usage_secs":-1,"quota_secs":45}}"#,
        r#"{"codex":{"usage_secs":1.5,"quota_secs":45}}"#,
        r#"{"codex":{"usage_secs":5,"quota_secs":null}}"#,
        r#"{"codex":{"usage_secs":5,"quota_secs":45,"command":"anything"}}"#,
    ] {
        let raw = format!(r#"{{"theme":"paper","motion":false,"refresh":{rates}}}"#);
        db.execute(
            "UPDATE metadata SET value=?1 WHERE name='desktop-preferences'",
            [raw],
        )
        .unwrap();
        assert!(store.desktop_preferences().is_err());
    }
}

#[test]
fn burnination_splash_migrates_default_true_persists_false_and_sanitizes_snapshot_burn() {
    use trogdor::model::{
        Account, AccountView, Observation, Policy, Provider, Readiness, Snapshot,
    };
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let db = rusqlite::Connection::open(dir.path().join("state.sqlite3")).unwrap();
    // Legacy JSON without `burnination_splash` must deserialize cleanly as true.
    db.execute(
        "INSERT OR REPLACE INTO metadata VALUES('desktop-preferences',?1)",
        [r#"{"theme":"midnight","motion":true}"#],
    )
    .unwrap();
    let mut prefs = store.desktop_preferences().unwrap();
    assert!(prefs.burnination_splash);
    prefs.burnination_splash = false;
    store.save_desktop_preferences(&prefs).unwrap();
    assert!(
        !Store::open(dir.path())
            .unwrap()
            .desktop_preferences()
            .unwrap()
            .burnination_splash
    );

    // Snapshot::burn() must ignore stale, NaN, ±Inf, negative rates and saturate f64::MAX overflow (never collapse to 0.0).
    let now = 1_700_000_000_000i64;
    let mk = |id: &str, tpm: f64, observed_at_ms: i64| AccountView {
        account: Account {
            id: id.into(),
            provider: Provider::Claude,
            enabled: true,
            authenticated: true,
            daily_token_limit: None,
        },
        readiness: Readiness::Ready,
        active: true,
        sessions: 0,
        observation: Some(Observation {
            observed_at_ms,
            source: "test".into(),
            windows: vec![],
            tokens_24h: 0,
            tokens_per_minute: tpm,
            usage_complete: true,
            quota_complete: true,
            note: None,
        }),
    };
    let snap = Snapshot {
        accounts: vec![
            mk("a", f64::INFINITY, now),
            mk("b", f64::NEG_INFINITY, now),
            mk("c", f64::NAN, now),
            mk("d", -500_000.0, now),
            mk("e", 999_999.0, now - 600_000), // stale beyond default 180s
            mk("f", 123_456.0, now),
        ],
        policy: Policy::default(),
        events: vec![],
        handoffs: vec![],
        service_seen_at_ms: Some(now),
        now_ms: now,
    };
    assert_eq!(snap.burn(), 123_456.0);
    // Live `now` one hour later must reject stale snapshot (returns None).
    assert_eq!(snap.burn_at(now + 3_600_000), None);

    // f64::MAX + f64::MAX must saturate to f64::MAX (never collapse to 0.0 or +Inf).
    let overflow_snap = Snapshot {
        accounts: vec![mk("x", f64::MAX, now), mk("y", f64::MAX, now)],
        policy: Policy::default(),
        events: vec![],
        handoffs: vec![],
        service_seen_at_ms: Some(now),
        now_ms: now,
    };
    assert_eq!(overflow_snap.burn(), f64::MAX);
    assert_eq!(overflow_snap.burn_at(now), Some(f64::MAX));
}

#[test]
fn chart_preferences_migrate_persist_per_screen_and_reject_hostile_fields() {
    use trogdor::model::{
        AccountDetailsViz, ChartPreferences, ModelMixViz, TimeSeriesViz, UsageSeriesMode,
    };
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let policy = store.policy().unwrap();
    let db = rusqlite::Connection::open(dir.path().join("state.sqlite3")).unwrap();

    // Legacy preferences JSON without `charts` must load defaults cleanly.
    db.execute(
        "INSERT OR REPLACE INTO metadata VALUES('desktop-preferences',?1)",
        [r#"{"theme":"graphite","motion":true}"#],
    )
    .unwrap();
    let mut prefs = store.desktop_preferences().unwrap();
    assert_eq!(prefs.charts, ChartPreferences::default());
    // Default charts must omit the key to keep serialization compact.
    let default_json = serde_json::to_string(&prefs).unwrap();
    assert!(!default_json.contains("\"charts\""));

    // Customize all 6 per-screen visualization choices independently.
    prefs.charts = ChartPreferences {
        usage_burn: TimeSeriesViz::Lollipop,
        usage_series_mode: UsageSeriesMode::RollingAvg,
        usage_models: ModelMixViz::Share,
        account_usage: TimeSeriesViz::Area,
        account_models: ModelMixViz::Donut,
        account_details: AccountDetailsViz::Gauges,
        cloud_usage: TimeSeriesViz::Lollipop,
    };
    let full_json = serde_json::to_string(&prefs).unwrap();
    assert!(
        full_json.len() < 1024,
        "serialized preferences with all charts set must remain well under 4096 bytes, got {}",
        full_json.len()
    );
    store.save_desktop_preferences(&prefs).unwrap();
    let reloaded = Store::open(dir.path())
        .unwrap()
        .desktop_preferences()
        .unwrap();
    assert_eq!(reloaded.charts, prefs.charts);
    // Policy remains completely isolated.
    assert_eq!(store.policy().unwrap(), policy);

    // Hostile unknown fields and unknown enum variants must fail closed.
    for bad in [
        r#"{"theme":"graphite","motion":true,"charts":{"usage_burn":"pie3d"}}"#,
        r#"{"theme":"graphite","motion":true,"charts":{"usage_series_mode":"ewma"}}"#,
        r#"{"theme":"graphite","motion":true,"charts":{"usage_burn":"bars","extra":"evil"}}"#,
        r#"{"theme":"graphite","motion":true,"charts":{"account_details":"radar"}}"#,
    ] {
        db.execute(
            "UPDATE metadata SET value=?1 WHERE name='desktop-preferences'",
            [bad],
        )
        .unwrap();
        assert!(store.desktop_preferences().is_err());
    }
}

#[test]
fn standby_quota_interval_migrates_persists_and_enforces_bounds() {
    use trogdor::model::{DEFAULT_STANDBY_QUOTA_SECS, MIN_STANDBY_QUOTA_SECS};
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let db = rusqlite::Connection::open(dir.path().join("state.sqlite3")).unwrap();
    db.execute(
        "INSERT OR REPLACE INTO metadata VALUES('desktop-preferences',?1)",
        [r#"{"theme":"graphite","motion":true}"#],
    )
    .unwrap();
    let mut prefs = store.desktop_preferences().unwrap();
    assert_eq!(prefs.standby_quota_secs, DEFAULT_STANDBY_QUOTA_SECS);
    assert!(!prefs.auto_refresh_sessions);
    assert!(!prefs.background_session_refresh(false, false));
    // Default omits key to keep JSON compact.
    assert!(
        !serde_json::to_string(&prefs)
            .unwrap()
            .contains("standby_quota_secs")
    );
    assert!(
        !serde_json::to_string(&prefs)
            .unwrap()
            .contains("auto_refresh_sessions")
    );
    prefs.auto_refresh_sessions = true;
    assert!(prefs.background_session_refresh(false, false));
    assert!(!prefs.background_session_refresh(true, false));
    assert!(!prefs.background_session_refresh(false, true));
    store.save_desktop_preferences(&prefs).unwrap();
    assert!(
        Store::open(dir.path())
            .unwrap()
            .desktop_preferences()
            .unwrap()
            .auto_refresh_sessions
    );
    prefs.auto_refresh_sessions = false;
    store.save_desktop_preferences(&prefs).unwrap();

    for valid in [
        MIN_STANDBY_QUOTA_SECS,
        900,
        DEFAULT_STANDBY_QUOTA_SECS,
        3_600,
        21_600,
        86_400,
    ] {
        prefs.standby_quota_secs = valid;
        store.save_desktop_preferences(&prefs).unwrap();
        assert_eq!(
            Store::open(dir.path())
                .unwrap()
                .desktop_preferences()
                .unwrap()
                .standby_quota_secs,
            valid
        );
    }

    for invalid in [0, MIN_STANDBY_QUOTA_SECS - 1, 86_401, u64::MAX] {
        prefs.standby_quota_secs = invalid;
        assert!(store.save_desktop_preferences(&prefs).is_err());
    }
    db.execute(
        "UPDATE metadata SET value=?1 WHERE name='desktop-preferences'",
        [r#"{"theme":"graphite","motion":true,"standby_quota_secs":60}"#],
    )
    .unwrap();
    assert!(store.desktop_preferences().is_err());

    // Dre-Synth & Pedurple ("purdurple" alias) persist cleanly.
    db.execute(
        "UPDATE metadata SET value=?1 WHERE name='desktop-preferences'",
        [r#"{"theme":"purdurple","motion":true}"#],
    )
    .unwrap();
    assert_eq!(
        store.desktop_preferences().unwrap().theme,
        DesktopTheme::Pedurple
    );
    db.execute(
        "UPDATE metadata SET value=?1 WHERE name='desktop-preferences'",
        [r#"{"theme":"dre-synth","motion":true}"#],
    )
    .unwrap();
    assert_eq!(
        store.desktop_preferences().unwrap().theme,
        DesktopTheme::DreSynth
    );
}

#[test]
fn auto_check_updates_migrates_true_persists_false_and_stays_off_for_demo_or_capture() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let db = rusqlite::Connection::open(dir.path().join("state.sqlite3")).unwrap();
    db.execute(
        "INSERT OR REPLACE INTO metadata VALUES('desktop-preferences',?1)",
        [r#"{"theme":"graphite","motion":true}"#],
    )
    .unwrap();
    let mut prefs = store.desktop_preferences().unwrap();
    assert!(prefs.auto_check_updates);
    assert!(prefs.background_update_check(false, false));
    assert!(!prefs.background_update_check(true, false));
    assert!(!prefs.background_update_check(false, true));
    assert!(!prefs.background_update_check(true, true));

    prefs.auto_check_updates = false;
    store.save_desktop_preferences(&prefs).unwrap();
    let saved = Store::open(dir.path())
        .unwrap()
        .desktop_preferences()
        .unwrap();
    assert!(!saved.auto_check_updates);
    assert!(!saved.background_update_check(false, false));
    let raw: String = db
        .query_row(
            "SELECT value FROM metadata WHERE name='desktop-preferences'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(raw.contains("\"auto_check_updates\":false"));

    for bad in [
        r#"{"theme":"graphite","motion":true,"auto_check_updates":"true"}"#,
        r#"{"theme":"graphite","motion":true,"auto_check_updates":1}"#,
        r#"{"theme":"graphite","motion":true,"auto_check_updates":null}"#,
        r#"{"theme":"graphite","motion":true,"auto_check_updates":{"on":true}}"#,
    ] {
        db.execute(
            "UPDATE metadata SET value=?1 WHERE name='desktop-preferences'",
            [bad],
        )
        .unwrap();
        assert!(store.desktop_preferences().is_err(), "{bad}");
    }
    db.execute(
        "UPDATE metadata SET value=?1 WHERE name='desktop-preferences'",
        [raw],
    )
    .unwrap();
    assert!(!store.desktop_preferences().unwrap().auto_check_updates);
}

#[test]
fn status_bar_view_defaults_to_token_burn_persists_all_variants_and_rejects_invalid() {
    use trogdor::model::StatusBarView;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let db = rusqlite::Connection::open(dir.path().join("state.sqlite3")).unwrap();

    // Missing field migrates cleanly to TokenBurn (normal default).
    db.execute(
        "INSERT OR REPLACE INTO metadata VALUES('desktop-preferences',?1)",
        [r#"{"theme":"graphite","motion":true}"#],
    )
    .unwrap();
    let mut prefs = store.desktop_preferences().unwrap();
    assert_eq!(prefs.status_bar_view, StatusBarView::TokenBurn);

    // Every variant persists and reloads accurately.
    for view in StatusBarView::ALL {
        prefs.status_bar_view = view;
        store.save_desktop_preferences(&prefs).unwrap();
        let reloaded = Store::open(dir.path())
            .unwrap()
            .desktop_preferences()
            .unwrap();
        assert_eq!(reloaded.status_bar_view, view);
    }

    // Unknown/hostile values fail closed.
    for bad in [
        r#"{"theme":"graphite","motion":true,"status_bar_view":"invalid"}"#,
        r#"{"theme":"graphite","motion":true,"status_bar_view":42}"#,
        r#"{"theme":"graphite","motion":true,"status_bar_view":null}"#,
    ] {
        db.execute(
            "UPDATE metadata SET value=?1 WHERE name='desktop-preferences'",
            [bad],
        )
        .unwrap();
        assert!(store.desktop_preferences().is_err(), "{bad}");
    }
}

#[test]
fn celebrations_and_milestone_records_migrate_round_trip_and_reject_hostile_values() {
    use trogdor::model::{CelebrationLevel, MilestoneRecords};
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let policy = store.policy().unwrap();
    let db = rusqlite::Connection::open(dir.path().join("state.sqlite3")).unwrap();

    // Legacy preferences JSON without `celebration_level` or `milestone_records` loads defaults cleanly.
    db.execute(
        "INSERT OR REPLACE INTO metadata VALUES('desktop-preferences',?1)",
        [r#"{"theme":"graphite","motion":true}"#],
    )
    .unwrap();
    let mut prefs = store.desktop_preferences().unwrap();
    assert_eq!(prefs.celebration_level, CelebrationLevel::Full);
    assert_eq!(prefs.milestone_records, MilestoneRecords::default());
    assert!(prefs.celebration_level.is_default());
    assert!(prefs.milestone_records.is_default());

    // Default values omit both keys to keep saved JSON compact.
    let default_json = serde_json::to_string(&prefs).unwrap();
    assert!(!default_json.contains("\"celebration_level\""));
    assert!(!default_json.contains("\"milestone_records\""));

    // Every CelebrationLevel variant + populated MilestoneRecords round-trips through SQLite.
    let populated = MilestoneRecords {
        best_tpm: 42_500.75,
        highest_token_tier: 100_000_000,
        highest_streak_tier: 100,
        dragon_breath_hearth: true,
        ..Default::default()
    };
    prefs.milestone_records = populated.clone();
    for level in CelebrationLevel::ALL {
        prefs.celebration_level = level;
        store.save_desktop_preferences(&prefs).unwrap();
        let reloaded = Store::open(dir.path())
            .unwrap()
            .desktop_preferences()
            .unwrap();
        assert_eq!(reloaded.celebration_level, level);
        assert_eq!(reloaded.milestone_records, populated);
    }
    // Policy remains completely untouched.
    assert_eq!(store.policy().unwrap(), policy);

    // Serialized payload with populated records remains compact and well under 4096 bytes.
    prefs.celebration_level = CelebrationLevel::Subtle;
    let serialized = serde_json::to_string(&prefs).unwrap();
    assert!(serialized.contains("\"celebration_level\":\"subtle\""));
    assert!(serialized.contains("\"milestone_records\""));
    assert!(serialized.len() < 1024, "got {} bytes", serialized.len());
    store.save_desktop_preferences(&prefs).unwrap();

    // Invalid MilestoneRecords are rejected before write without clobbering saved state.
    for invalid in [
        MilestoneRecords {
            best_tpm: f64::NAN,
            ..Default::default()
        },
        MilestoneRecords {
            best_tpm: f64::INFINITY,
            ..Default::default()
        },
        MilestoneRecords {
            best_tpm: f64::NEG_INFINITY,
            ..Default::default()
        },
        MilestoneRecords {
            best_tpm: -1.0,
            ..Default::default()
        },
        MilestoneRecords {
            best_tpm: 1_000_000_000_001.0,
            ..Default::default()
        },
        MilestoneRecords {
            highest_token_tier: 1_000_000_000_000_001,
            ..Default::default()
        },
        MilestoneRecords {
            highest_streak_tier: 36_501,
            ..Default::default()
        },
    ] {
        let mut bad_prefs = prefs.clone();
        bad_prefs.milestone_records = invalid;
        assert!(store.save_desktop_preferences(&bad_prefs).is_err());
    }
    let still_valid = store.desktop_preferences().unwrap();
    assert_eq!(still_valid.celebration_level, CelebrationLevel::Subtle);
    assert_eq!(still_valid.milestone_records, populated);

    // Hostile DB payloads fail closed on load.
    for bad in [
        r#"{"theme":"graphite","motion":true,"celebration_level":"ludicrous"}"#,
        r#"{"theme":"graphite","motion":true,"celebration_level":1}"#,
        r#"{"theme":"graphite","motion":true,"celebration_level":null}"#,
        r#"{"theme":"graphite","motion":true,"milestone_records":{"best_tpm":-5.0}}"#,
        r#"{"theme":"graphite","motion":true,"milestone_records":{"best_tpm":1e13}}"#,
        r#"{"theme":"graphite","motion":true,"milestone_records":{"highest_token_tier":1000000000000001}}"#,
        r#"{"theme":"graphite","motion":true,"milestone_records":{"highest_streak_tier":36501}}"#,
        r#"{"theme":"graphite","motion":true,"milestone_records":{"best_tpm":10.0,"extra":"evil"}}"#,
    ] {
        db.execute(
            "UPDATE metadata SET value=?1 WHERE name='desktop-preferences'",
            [bad],
        )
        .unwrap();
        assert!(store.desktop_preferences().is_err(), "{bad}");
    }

    // Streak hearth tier thresholds and dragon_breath_hearth override.
    for (days, dragon_breath, expected) in [
        (0, false, 0),
        (6, false, 0),
        (7, false, 1),
        (29, false, 1),
        (30, false, 2),
        (99, false, 2),
        (100, false, 3),
        (0, true, 3),
        (6, true, 3),
        (7, true, 3),
        (29, true, 3),
        (30, true, 3),
        (99, true, 3),
        (100, true, 3),
    ] {
        assert_eq!(
            MilestoneRecords::streak_hearth_tier(days, dragon_breath),
            expected,
            "days={days}, dragon_breath={dragon_breath}"
        );
    }
}
