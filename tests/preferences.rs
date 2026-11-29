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
