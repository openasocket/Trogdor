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
