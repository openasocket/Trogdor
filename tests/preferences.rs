use trogdor::{
    model::{DesktopPreferences, DesktopTheme},
    store::Store,
};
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
