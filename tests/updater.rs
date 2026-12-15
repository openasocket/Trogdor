//! Hostile regressions for the public update boundary.
//!
//! These tests stay on the crate API: semver, release parsing, URL allowlists,
//! checksum files, tar extraction, and the saved launch-check preference.
//! They do not contact GitHub.

use std::{fs, io::Write, path::Path};

use trogdor::{
    model::DesktopPreferences,
    store::Store,
    updater::{
        MAX_BUNDLE_BYTES, MAX_RELEASE_JSON_BYTES, PlatformTarget, ReleaseVerifyingKey, SUMS_NAME,
        SUMS_SIG_NAME, SemVer, Sha256Sums, UpdateAsset, UpdateCheckState, UpdateConfig, UpdateInfo,
        configured_release_verifying_keys, designated_requirement_for_team, enforce_codesign_team,
        parse_codesign_metadata, parse_latest_release, parse_release_verifying_keys,
        platform_asset_name, sanitize_release_notes, validate_apple_team_id, validate_asset_url,
        validate_release_page_url, verify_staged_manifest_with_keys,
        verify_sums_signature_with_keys,
    },
};

fn config(version: &str, os: &str, arch: &str) -> UpdateConfig {
    UpdateConfig::builtin()
        .with_current(SemVer::parse(version).unwrap())
        .with_target(os, arch)
        .unwrap()
}

fn release_json(
    tag: &str,
    html_url: &str,
    body: &str,
    assets: &[(&str, &str, Option<u64>)],
) -> Vec<u8> {
    let assets: Vec<_> = assets
        .iter()
        .map(|(name, url, size)| {
            serde_json::json!({
                "name": name,
                "browser_download_url": url,
                "size": size,
            })
        })
        .collect();
    serde_json::to_vec(&serde_json::json!({
        "tag_name": tag,
        "draft": false,
        "prerelease": SemVer::parse(tag).is_ok_and(|v| v.is_prerelease()),
        "html_url": html_url,
        "body": body,
        "assets": assets,
    }))
    .unwrap()
}

fn page(tag: &str) -> String {
    format!("https://github.com/openasocket/Trogdor/releases/tag/{tag}")
}

fn asset_url(tag: &str, name: &str) -> String {
    format!("https://github.com/openasocket/Trogdor/releases/download/{tag}/{name}")
}

fn platform_assets(tag: &str, version: &str) -> Vec<(String, String, Option<u64>)> {
    let mut assets = Vec::new();
    for (os, arch) in [
        ("macos", "arm64"),
        ("linux", "x86_64"),
        ("windows", "x86_64"),
    ] {
        let name = platform_asset_name(
            &SemVer::parse(version).unwrap(),
            &PlatformTarget::new(os, arch).unwrap(),
        );
        assets.push((name.clone(), asset_url(tag, &name), Some(4096)));
    }
    let sums = SUMS_NAME.to_string();
    assets.push((sums.clone(), asset_url(tag, &sums), Some(128)));
    let sums_sig = SUMS_SIG_NAME.to_string();
    assets.push((sums_sig.clone(), asset_url(tag, &sums_sig), Some(256)));
    assets
}

fn borrowed(assets: &[(String, String, Option<u64>)]) -> Vec<(&str, &str, Option<u64>)> {
    assets
        .iter()
        .map(|(name, url, size)| (name.as_str(), url.as_str(), *size))
        .collect()
}

#[test]
fn semver_orders_prereleases_and_rejects_hostile_text() {
    let rc = SemVer::parse("v0.2.0-rc.1").unwrap();
    let stable = SemVer::parse("0.2.0").unwrap();
    assert!(rc < stable, "0.2.0-rc.1 must sort below 0.2.0");
    assert!(rc.is_prerelease());
    assert!(!stable.is_prerelease());
    assert_eq!(
        SemVer::parse("V1.2.3").unwrap(),
        SemVer::parse("1.2.3").unwrap()
    );
    assert!(SemVer::parse("1.0.0-1").unwrap() < SemVer::parse("1.0.0-alpha").unwrap());
    assert!(SemVer::parse("1.0.0-alpha").unwrap() < SemVer::parse("1.0.0-alpha.1").unwrap());
    assert!(SemVer::parse("1.0.0-alpha.1").unwrap() < SemVer::parse("1.0.0-alpha.beta").unwrap());
    assert!(SemVer::parse("1.0.0-alpha.beta").unwrap() < SemVer::parse("1.0.0-beta").unwrap());
    assert!(SemVer::parse("1.0.0-beta").unwrap() < SemVer::parse("1.0.0-beta.2").unwrap());
    assert!(SemVer::parse("1.0.0-beta.2").unwrap() < SemVer::parse("1.0.0-beta.11").unwrap());
    assert!(SemVer::parse("1.0.0-beta.11").unwrap() < SemVer::parse("1.0.0-rc.1").unwrap());
    assert!(SemVer::parse("1.0.0-rc.1").unwrap() < SemVer::parse("1.0.0").unwrap());
    assert_eq!(
        SemVer::parse("1.2.3+build.7").unwrap(),
        SemVer::parse("1.2.3").unwrap()
    );
    assert!(SemVer::parse("1.2.3+build.7").unwrap() < SemVer::parse("1.2.4").unwrap());

    for bad in [
        "",
        "v",
        "V",
        "1.2",
        "1",
        "01.2.3",
        "1.02.3",
        "1.2.03",
        "1.2.3-",
        "1.2.3-rc..1",
        "1.2.3.4",
        "1.2.3 ",
        "1.2.3\n",
        "1.2.3\u{1b}",
        "1.2.3-01",
        "1.2.3-rc_1",
        "1.2.3+..",
        "1.2.3+",
        "-1.2.3",
        "v1.2.3-rc.1\n",
        "../1.2.3",
        "1.2.3-🔥",
    ] {
        assert!(SemVer::parse(bad).is_err(), "{bad:?}");
    }
    assert!(SemVer::parse(&"1".repeat(10_000)).is_err());
    assert!(SemVer::parse(&format!("1.0.{}", "9".repeat(200))).is_err());
    assert!(SemVer::parse(&format!("1.0.0-{}", "a".repeat(10_000))).is_err());
}

#[test]
fn release_parser_selects_one_platform_asset() {
    let owned = platform_assets("v0.2.0", "0.2.0");
    let assets = borrowed(&owned);
    let bytes = release_json("v0.2.0", &page("v0.2.0"), "Maintenance release.", &assets);
    for (os, arch, expect) in [
        ("macos", "arm64", "trogdor-0.2.0-macos-arm64.tar.gz"),
        ("linux", "x86_64", "trogdor-0.2.0-linux-x86_64.tar.gz"),
        ("windows", "x86_64", "trogdor-0.2.0-windows-x86_64.tar.gz"),
        ("linux", "aarch64", "trogdor-0.2.0-linux-arm64.tar.gz"),
    ] {
        if expect.ends_with("linux-arm64.tar.gz") {
            let state = parse_latest_release(&bytes, &config("0.1.0", os, arch)).unwrap_err();
            assert!(
                state.to_string().contains("archive"),
                "missing linux-arm64 must fail closed: {state}"
            );
            continue;
        }
        let state = parse_latest_release(&bytes, &config("0.1.0", os, arch)).unwrap();
        let info = state.update().unwrap();
        assert_eq!(info.asset.name, expect);
        assert_eq!(info.sums.name, SUMS_NAME);
        assert_eq!(info.sums_sig.name, SUMS_SIG_NAME);
        assert!(
            info.html_url
                .starts_with("https://github.com/openasocket/Trogdor/")
        );
        assert!(!info.html_url.chars().any(|c| c.is_control()));
    }

    assert!(matches!(
        parse_latest_release(&bytes, &config("0.2.0", "macos", "arm64")).unwrap(),
        UpdateCheckState::UpToDate
    ));
    assert!(matches!(
        parse_latest_release(&bytes, &config("9.0.0", "macos", "arm64")).unwrap(),
        UpdateCheckState::UpToDate
    ));
    assert!(PlatformTarget::new("freebsd", "x86_64").is_err());
    assert!(PlatformTarget::new("macos", "wasm32").is_err());
}

#[test]
fn prerelease_tags_do_not_outrank_the_stable_release() {
    let rc_name = "trogdor-0.2.0-rc.1-macos-arm64.tar.gz";
    let rc = release_json(
        "v0.2.0-rc.1",
        &page("v0.2.0-rc.1"),
        "candidate",
        &[
            (rc_name, &asset_url("v0.2.0-rc.1", rc_name), Some(2048)),
            (SUMS_NAME, &asset_url("v0.2.0-rc.1", SUMS_NAME), Some(64)),
            (
                SUMS_SIG_NAME,
                &asset_url("v0.2.0-rc.1", SUMS_SIG_NAME),
                Some(256),
            ),
        ],
    );
    assert!(matches!(
        parse_latest_release(&rc, &config("0.2.0", "macos", "arm64")).unwrap(),
        UpdateCheckState::NoPublishedRelease
    ));
    let offered = parse_latest_release(&rc, &config("0.2.0-rc.1", "macos", "arm64"));
    assert!(
        matches!(offered, Ok(UpdateCheckState::NoPublishedRelease)),
        "the same prerelease is not an update: {offered:?}"
    );
    let newer = parse_latest_release(
        &rc,
        &config("0.1.0", "macos", "arm64").with_channel(trogdor::updater::UpdateChannel::Rc),
    )
    .unwrap();
    assert_eq!(
        newer.update().unwrap().version,
        SemVer::parse("0.2.0-rc.1").unwrap()
    );

    let stable_name = "trogdor-0.2.0-macos-arm64.tar.gz";
    let stable = release_json(
        "v0.2.0",
        &page("v0.2.0"),
        "stable",
        &[
            (stable_name, &asset_url("v0.2.0", stable_name), Some(2048)),
            (SUMS_NAME, &asset_url("v0.2.0", SUMS_NAME), Some(64)),
            (
                SUMS_SIG_NAME,
                &asset_url("v0.2.0", SUMS_SIG_NAME),
                Some(256),
            ),
        ],
    );
    let upgrade = parse_latest_release(&stable, &config("0.2.0-rc.1", "macos", "arm64")).unwrap();
    assert_eq!(
        upgrade.update().unwrap().version,
        SemVer::parse("0.2.0").unwrap()
    );
}

#[test]
fn release_parser_rejects_hostile_pages_assets_and_ansi_notes() {
    let name = "trogdor-0.2.0-macos-arm64.tar.gz";
    let good_assets = vec![
        (name.to_string(), asset_url("v0.2.0", name), Some(1024u64)),
        (
            SUMS_NAME.to_string(),
            asset_url("v0.2.0", SUMS_NAME),
            Some(64u64),
        ),
        (
            SUMS_SIG_NAME.to_string(),
            asset_url("v0.2.0", SUMS_SIG_NAME),
            Some(256u64),
        ),
    ];
    let good = borrowed(&good_assets);
    let painted = "hello \u{1b}[31mred\u{1b}[0m \u{1b}]0;pwn\u{7}ok \u{202e}next".to_string();
    let bytes = release_json("v0.2.0", &page("v0.2.0"), &painted, &good);
    let info = parse_latest_release(&bytes, &config("0.1.0", "macos", "arm64"))
        .unwrap()
        .update()
        .unwrap()
        .clone();
    assert_eq!(info.notes, "hello red ok next");
    assert!(
        !info
            .notes
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
    );
    assert_eq!(
        sanitize_release_notes("notes \u{1b}]0;pwn\u{7}ok\u{202e}!"),
        "notes ok!"
    );

    let mut hostile = serde_json::from_slice::<serde_json::Value>(&bytes).unwrap();
    for url in [
        "http://github.com/openasocket/Trogdor/releases/tag/v0.2.0",
        "file:///tmp/release.html",
        "https://evil.example/releases/tag/v0.2.0",
        "https://github.com.evil/openasocket/Trogdor/releases/tag/v0.2.0",
        "https://github.com/attacker/Trogdor/releases/tag/v0.2.0",
        "https://github.com/openasocket/Trogdor/releases/tag/v0.2.0\n",
        "https://github.com/openasocket/Trogdor/releases/tag/v0.2.0\u{1b}[31m",
        "https://user:pass@github.com/openasocket/Trogdor/releases/tag/v0.2.0",
        "https://github.com/openasocket/Trogdor/releases/../admin",
        "javascript:alert(1)",
    ] {
        hostile["html_url"] = serde_json::json!(url);
        let err = parse_latest_release(
            &serde_json::to_vec(&hostile).unwrap(),
            &config("0.1.0", "macos", "arm64"),
        );
        assert!(err.is_err(), "{url}");
        assert!(validate_release_page_url(url, &UpdateConfig::builtin()).is_err());
    }

    hostile["html_url"] = serde_json::json!(page("v0.2.0"));
    hostile["assets"][0]["browser_download_url"] = serde_json::json!(
        "http://github.com/openasocket/Trogdor/releases/download/v0.2.0/trogdor-0.2.0-macos-arm64.tar.gz"
    );
    assert!(
        parse_latest_release(
            &serde_json::to_vec(&hostile).unwrap(),
            &config("0.1.0", "macos", "arm64")
        )
        .is_err()
    );
    hostile["assets"][0]["browser_download_url"] =
        serde_json::json!("file:///tmp/trogdor-0.2.0-macos-arm64.tar.gz");
    assert!(
        parse_latest_release(
            &serde_json::to_vec(&hostile).unwrap(),
            &config("0.1.0", "macos", "arm64")
        )
        .is_err()
    );
    hostile["assets"][0]["browser_download_url"] =
        serde_json::json!("https://evil.example/trogdor-0.2.0-macos-arm64.tar.gz");
    assert!(
        parse_latest_release(
            &serde_json::to_vec(&hostile).unwrap(),
            &config("0.1.0", "macos", "arm64")
        )
        .is_err()
    );

    let cfg = config("0.1.0", "macos", "arm64");
    let version = SemVer::parse("0.2.0").unwrap();
    for raw in [
        "http://github.com/openasocket/Trogdor/releases/download/v0.2.0/trogdor-0.2.0-macos-arm64.tar.gz",
        "file:///tmp/trogdor-0.2.0-macos-arm64.tar.gz",
        "https://evil.example/trogdor-0.2.0-macos-arm64.tar.gz",
        "https://objects.githubusercontent.com.evil/trogdor-0.2.0-macos-arm64.tar.gz",
        "https://github.com/openasocket/Trogdor/releases/download/v0.2.0/../trogdor-0.2.0-macos-arm64.tar.gz",
        "https://user:pass@github.com/openasocket/Trogdor/releases/download/v0.2.0/trogdor-0.2.0-macos-arm64.tar.gz",
        "https://github.com/openasocket/NotTrogdor/releases/download/v0.2.0/trogdor-0.2.0-macos-arm64.tar.gz",
    ] {
        assert!(
            validate_asset_url(raw, &cfg, &version, name).is_err(),
            "{raw}"
        );
    }

    for tag in [
        "",
        "v",
        "not-a-version",
        "1.2.3\n",
        "../0.2.0",
        &"v".repeat(200),
    ] {
        let bytes = release_json(tag, &page("v0.2.0"), "x", &good);
        assert!(parse_latest_release(&bytes, &cfg).is_err(), "{tag}");
    }
    let huge = vec![b' '; MAX_RELEASE_JSON_BYTES + 1];
    assert!(parse_latest_release(&huge, &cfg).is_err());
    let duplicated = release_json(
        "v0.2.0",
        &page("v0.2.0"),
        "x",
        &[
            (name, &asset_url("v0.2.0", name), Some(1024)),
            (name, &asset_url("v0.2.0", name), Some(1024)),
            (SUMS_NAME, &asset_url("v0.2.0", SUMS_NAME), Some(64)),
            (
                SUMS_SIG_NAME,
                &asset_url("v0.2.0", SUMS_SIG_NAME),
                Some(256),
            ),
        ],
    );
    assert!(parse_latest_release(&duplicated, &cfg).is_err());
    let unsigned_manifest = release_json(
        "v0.2.0",
        &page("v0.2.0"),
        "x",
        &[
            (name, &asset_url("v0.2.0", name), Some(1024)),
            (SUMS_NAME, &asset_url("v0.2.0", SUMS_NAME), Some(64)),
        ],
    );
    assert!(
        parse_latest_release(&unsigned_manifest, &cfg).is_err(),
        "release missing SHA256SUMS.sig must fail closed"
    );
    let oversized = release_json(
        "v0.2.0",
        &page("v0.2.0"),
        "x",
        &[
            (
                name,
                &asset_url("v0.2.0", name),
                Some(MAX_BUNDLE_BYTES as u64 + 1),
            ),
            (SUMS_NAME, &asset_url("v0.2.0", SUMS_NAME), Some(64)),
            (
                SUMS_SIG_NAME,
                &asset_url("v0.2.0", SUMS_SIG_NAME),
                Some(256),
            ),
        ],
    );
    assert!(parse_latest_release(&oversized, &cfg).is_err());

    let tagged = "v0.2.0+build.7";
    let build_url =
        format!("https://github.com/openasocket/Trogdor/releases/download/{tagged}/{name}");
    let with_build = release_json(
        tagged,
        &page(tagged),
        "build",
        &[
            (name, build_url.as_str(), Some(1024)),
            (SUMS_NAME, &asset_url(tagged, SUMS_NAME), Some(64)),
            (SUMS_SIG_NAME, &asset_url(tagged, SUMS_SIG_NAME), Some(256)),
        ],
    );
    let offered = parse_latest_release(&with_build, &cfg).unwrap();
    let info = offered.update().unwrap();
    assert_eq!(info.version, SemVer::parse("0.2.0").unwrap());
    assert!(info.asset.url.contains("v0.2.0+build.7"));
    assert_eq!(info.asset.name, name);
}

#[test]
fn sha256sums_accepts_the_matching_file_and_rejects_mismatch_and_links() {
    let dir = tempfile::tempdir().unwrap();
    let name = "trogdor-0.2.0-macos-arm64.tar.gz";
    let path = dir.path().join(name);
    fs::write(&path, b"archive-bytes").unwrap();
    let hex = sha256_hex(b"archive-bytes");
    let sums = Sha256Sums::parse(&format!("{hex}  {name}\n")).unwrap();
    sums.verify_file(name, &path).unwrap();
    let upper = Sha256Sums::parse(&format!("{}  {name}\n", hex.to_ascii_uppercase())).unwrap();
    upper.verify_file(name, &path).unwrap();
    let binary = Sha256Sums::parse(&format!("{hex} *{name}\n")).unwrap();
    binary.verify_file(name, &path).unwrap();

    let mut flipped = hex.clone();
    flipped.replace_range(0..1, if flipped.starts_with('a') { "b" } else { "a" });
    let bad = Sha256Sums::parse(&format!("{flipped}  {name}\n")).unwrap();
    let err = bad.verify_file(name, &path).unwrap_err();
    assert!(err.to_string().contains("checksum"), "{err}");

    assert!(Sha256Sums::parse(&format!("../evil  {hex}\n")).is_err());
    assert!(Sha256Sums::parse(&format!("{hex}  ../evil\n")).is_err());
    assert!(Sha256Sums::parse(&format!("{hex}  {name}\n{hex}  {name}\n")).is_err());
    assert!(Sha256Sums::parse("").is_err());
    assert!(Sha256Sums::parse(&format!("zzzz{}  {name}\n", "aa")).is_err());
    assert!(Sha256Sums::parse(&format!("{hex}  {name}\0\n")).is_err());
    assert!(sums.verify_file("missing.tar.gz", &path).is_err());

    let outside = dir.path().join("outside");
    fs::write(&outside, b"archive-bytes").unwrap();
    #[cfg(unix)]
    {
        let link = dir.path().join("linked.tar.gz");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(
            sums.verify_file(name, &link).is_err(),
            "checksum verification must not follow a symlink"
        );
        assert_eq!(fs::read(&outside).unwrap(), b"archive-bytes");
    }
}

#[tokio::test]
async fn install_refuses_hostile_urls_before_creating_a_stage() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().canonicalize().unwrap();
    fs::write(data.join("state.sqlite3"), b"db-bytes").unwrap();
    fs::write(data.join("active-defaults.json"), b"defaults").unwrap();
    let cfg = config("0.1.0", "macos", "arm64");
    let version = SemVer::parse("0.2.0").unwrap();
    let name = platform_asset_name(&version, cfg.target());
    let mut info = UpdateInfo {
        version: version.clone(),
        tag: "v0.2.0".into(),
        html_url: page("v0.2.0"),
        notes: "notes".into(),
        asset: UpdateAsset {
            name: name.clone(),
            url: asset_url("v0.2.0", &name),
            size: 1024,
        },
        sums: UpdateAsset {
            name: SUMS_NAME.into(),
            url: asset_url("v0.2.0", SUMS_NAME),
            size: 128,
        },
        sums_sig: UpdateAsset {
            name: SUMS_SIG_NAME.into(),
            url: asset_url("v0.2.0", SUMS_SIG_NAME),
            size: 256,
        },
    };

    info.version = SemVer::parse("0.1.0").unwrap();
    assert!(
        trogdor::updater::download_and_stage_update(&cfg, &info, &data)
            .await
            .is_err()
    );
    info.version = version;
    for url in [
        "http://github.com/openasocket/Trogdor/releases/download/v0.2.0/trogdor-0.2.0-macos-arm64.tar.gz",
        "file:///tmp/trogdor-0.2.0-macos-arm64.tar.gz",
        "https://evil.example/trogdor-0.2.0-macos-arm64.tar.gz",
    ] {
        info.asset.url = url.into();
        assert!(
            trogdor::updater::download_and_stage_update(&cfg, &info, &data)
                .await
                .is_err(),
            "{url}"
        );
    }
    info.asset.url = asset_url("v0.2.0", &name);
    info.asset.name = "../evil.tar.gz".into();
    assert!(
        trogdor::updater::download_and_stage_update(&cfg, &info, &data)
            .await
            .is_err()
    );
    assert!(!data.join("updates").exists());
    assert_eq!(fs::read(data.join("state.sqlite3")).unwrap(), b"db-bytes");
    assert_eq!(
        fs::read(data.join("active-defaults.json")).unwrap(),
        b"defaults"
    );
}

#[test]
fn extract_rejects_traversal_absolute_paths_and_symlink_escapes() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("good.tar.gz");
    fs::write(
        &archive,
        gzip_tar(&[
            (ustar("Trogdor.app", b'5', "", 0), b""),
            (ustar("Trogdor.app/Contents", b'5', "", 0), b""),
            (ustar("Trogdor.app/Contents/Info.plist", b'0', "", 2), b"ok"),
        ]),
    )
    .unwrap();
    let dest = dir.path().join("extract");
    fs::create_dir(&dest).unwrap();
    let app = trogdor::updater::extract_release_app(&archive, &dest).unwrap();
    assert_eq!(fs::read(app.join("Contents/Info.plist")).unwrap(), b"ok");

    for (name, flag, link, body) in [
        ("../evil", b'0', "", &b"pwn"[..]),
        ("/tmp/evil", b'0', "", &b"pwn"[..]),
        ("Trogdor.app/../../evil", b'0', "", &b"pwn"[..]),
        ("Trogdor.app/../evil", b'0', "", &b"pwn"[..]),
        ("Trogdor.app/Contents/MacOS/link", b'2', "/tmp/evil", b""),
        ("Trogdor.app/Contents/MacOS/rel", b'2', "../../evil", b""),
        ("Trogdor.app", b'2', "/tmp/evil", b""),
        ("Trogdor.app/Other.app/x", b'0', "", &b"pwn"[..]),
        ("Trogdor.app/Contents\\evil", b'0', "", &b"pwn"[..]),
        ("Trogdor.app\\Contents/evil", b'0', "", &b"pwn"[..]),
        ("Trogdor.app/Contents\\..\\evil", b'0', "", &b"pwn"[..]),
        ("C:\\Trogdor.app\\evil", b'0', "", &b"pwn"[..]),
    ] {
        let root = tempfile::tempdir().unwrap();
        let outside = root.path().join("evil");
        let archive = root.path().join("bad.tar.gz");
        fs::write(
            &archive,
            gzip_tar(&[(ustar(name, flag, link, body.len() as u64), body)]),
        )
        .unwrap();
        let dest = root.path().join("extract");
        fs::create_dir(&dest).unwrap();
        assert!(
            trogdor::updater::extract_release_app(&archive, &dest).is_err(),
            "{name}"
        );
        assert!(!outside.exists(), "{name} wrote outside the stage");
        assert!(!dest.join("evil").exists(), "{name}");
        assert!(!link_exists(&dest), "{name} left a symlink in the stage");
    }

    #[cfg(unix)]
    {
        let root = tempfile::tempdir().unwrap();
        let real = root.path().join("real");
        fs::create_dir(&real).unwrap();
        fs::write(real.join("marker"), b"keep").unwrap();
        let linked = root.path().join("linked");
        std::os::unix::fs::symlink(&real, &linked).unwrap();
        assert!(trogdor::updater::extract_release_app(&archive, &linked).is_err());
        assert_eq!(fs::read(real.join("marker")).unwrap(), b"keep");
        assert!(!real.join("Trogdor.app").exists());

        let parent = root.path().join("parent");
        fs::create_dir(&parent).unwrap();
        let stage = parent.join("stage");
        fs::create_dir(&stage).unwrap();
        let parent_link = root.path().join("parent-link");
        std::os::unix::fs::symlink(&parent, &parent_link).unwrap();
        let via = parent_link.join("stage");
        assert!(trogdor::updater::extract_release_app(&archive, &via).is_err());
        assert_eq!(fs::read_dir(&stage).unwrap().count(), 0);

        let archive_link = root.path().join("archive-link.tar.gz");
        std::os::unix::fs::symlink(&archive, &archive_link).unwrap();
        let clean = root.path().join("clean");
        fs::create_dir(&clean).unwrap();
        assert!(trogdor::updater::extract_release_app(&archive_link, &clean).is_err());
        assert_eq!(fs::read_dir(&clean).unwrap().count(), 0);
    }
}

#[test]
fn store_open_accepts_a_real_temp_dir_and_rejects_a_linked_parent() {
    let dir = tempfile::tempdir().unwrap();
    Store::open(dir.path()).expect("OS temp aliases are real directories");
    #[cfg(unix)]
    {
        let root = tempfile::tempdir().unwrap();
        let real = root.path().join("real");
        fs::create_dir(&real).unwrap();
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(Store::open(&link).is_err());
        assert!(!link.join("state.sqlite3").exists());
    }
}

#[test]
fn missing_auto_check_key_migrates_true_and_non_booleans_fail_closed() {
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
    assert!(DesktopPreferences::default().auto_check_updates);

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

fn sha256_hex(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn gzip_tar(headers_and_bodies: &[([u8; 512], &[u8])]) -> Vec<u8> {
    let mut raw = Vec::new();
    for (header, body) in headers_and_bodies {
        raw.extend_from_slice(header);
        raw.extend_from_slice(body);
        let pad = (512 - (body.len() % 512)) % 512;
        raw.extend(std::iter::repeat_n(0, pad));
    }
    raw.extend(std::iter::repeat_n(0u8, 1024));
    let mut out = Vec::new();
    let mut enc = flate2::write::GzEncoder::new(&mut out, flate2::Compression::default());
    enc.write_all(&raw).unwrap();
    enc.finish().unwrap();
    out
}

fn ustar(name: &str, typeflag: u8, link: &str, size: u64) -> [u8; 512] {
    assert!(name.len() < 100, "{name}");
    assert!(link.len() < 100, "{link}");
    let mut header = [0u8; 512];
    header[..name.len()].copy_from_slice(name.as_bytes());
    let mode = format!("{:07o}\0", 0o644);
    header[100..108].copy_from_slice(mode.as_bytes());
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    let size_field = format!("{size:011o}\0");
    header[124..136].copy_from_slice(size_field.as_bytes());
    header[136..148].copy_from_slice(b"00000000000\0");
    header[148..156].fill(b' ');
    header[156] = typeflag;
    header[157..157 + link.len()].copy_from_slice(link.as_bytes());
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
    let sum_field = format!("{sum:06o}\0 ");
    header[148..156].copy_from_slice(sum_field.as_bytes());
    header
}

fn link_exists(root: &Path) -> bool {
    fn walk(path: &Path) -> bool {
        let Ok(meta) = fs::symlink_metadata(path) else {
            return false;
        };
        if meta.file_type().is_symlink() {
            return true;
        }
        if meta.is_dir() {
            let Ok(entries) = fs::read_dir(path) else {
                return false;
            };
            for entry in entries.flatten() {
                if walk(&entry.path()) {
                    return true;
                }
            }
        }
        false
    }
    walk(root)
}

#[test]
fn release_channels_filter_and_order_the_real_feed_parser() {
    use trogdor::updater::{UpdateChannel, parse_release_list};
    fn doc(version: &str) -> serde_json::Value {
        let tag = format!("v{version}");
        let assets = platform_assets(&tag, version);
        let refs: Vec<_> = assets
            .iter()
            .map(|(n, u, s)| (n.as_str(), u.as_str(), *s))
            .collect();
        serde_json::from_slice(&release_json(&tag, &page(&tag), "release", &refs)).unwrap()
    }
    let stable = config("0.1.0", "macos", "arm64");
    let rc = stable.clone().with_channel(UpdateChannel::Rc);
    let parse = |docs: Vec<serde_json::Value>, cfg: &UpdateConfig| {
        parse_release_list(&serde_json::to_vec(&docs).unwrap(), cfg)
    };
    let mut draft = doc("9.0.0");
    draft["draft"] = true.into();
    let mut misflagged = doc("8.0.0");
    misflagged["prerelease"] = true.into();
    let mut unflagged_rc = doc("7.0.0-rc.1");
    unflagged_rc["prerelease"] = false.into();
    let docs = vec![
        doc("0.2.0-rc.9"),
        doc("0.1.1"),
        draft,
        doc("0.2.0-rc.10"),
        doc("9.0.0-beta.1"),
        misflagged,
        unflagged_rc,
    ];
    assert_eq!(
        parse(docs.clone(), &rc)
            .unwrap()
            .update()
            .unwrap()
            .version
            .to_string(),
        "0.2.0-rc.10"
    );
    assert_eq!(
        parse(docs, &stable)
            .unwrap()
            .update()
            .unwrap()
            .version
            .to_string(),
        "0.1.1"
    );
    assert_eq!(
        parse(vec![], &rc).unwrap(),
        UpdateCheckState::NoPublishedRelease
    );
    assert_eq!(
        parse(vec![doc("0.2.0-rc.1")], &stable).unwrap(),
        UpdateCheckState::NoPublishedRelease
    );
    assert_eq!(
        parse(vec![doc("0.2.0-rc.10"), doc("0.2.0")], &rc)
            .unwrap()
            .update()
            .unwrap()
            .version
            .to_string(),
        "0.2.0"
    );
    assert_eq!(
        parse(
            vec![doc("0.2.0-rc.10")],
            &rc.clone().with_current(SemVer::parse("0.2.0").unwrap())
        )
        .unwrap(),
        UpdateCheckState::UpToDate
    );
    let mut hostile = doc("0.2.0-rc.11");
    hostile["assets"][0]["browser_download_url"] = "https://evil.example/rc.tar.gz".into();
    assert!(parse(vec![doc("0.2.0-rc.10"), hostile], &rc).is_err());
    let mut missing = doc("0.3.0-rc.1");
    missing["assets"] = serde_json::json!([]);
    assert!(parse(vec![doc("0.2.0-rc.10"), missing], &rc).is_err());
    assert!(parse(vec![doc("0.2.0"); 101], &rc).is_err());
    assert!(parse_release_list(&vec![b' '; 4 * 1024 * 1024 + 1], &rc).is_err());
    for bad in [
        "0.2.0-rc.0",
        "0.2.0-rc",
        "0.2.0-alpha.1",
        "0.2.0-rc.1.extra",
    ] {
        assert!(!UpdateChannel::Rc.allows(&SemVer::parse(bad).unwrap()));
    }
}

#[tokio::test]
async fn installer_refuses_wrong_channel_before_network_or_disk_changes() {
    let dir = tempfile::tempdir().unwrap();
    let mut info = trogdor::updater::capture_available_fixture();
    info.version = SemVer::parse("9.0.0-rc.1").unwrap();
    let error =
        trogdor::updater::download_and_stage_update(&UpdateConfig::builtin(), &info, dir.path())
            .await
            .unwrap_err();
    assert!(error.to_string().contains("update channel"));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn channel_preferences_are_strict_persistent_and_migrate_to_stable() {
    use trogdor::{model::DesktopPreferences, updater::UpdateChannel};
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let mut prefs: DesktopPreferences =
        serde_json::from_str(r#"{"theme":"graphite","motion":true}"#).unwrap();
    assert_eq!(prefs.update_channel, UpdateChannel::Stable);
    prefs.update_channel = UpdateChannel::Rc;
    store.save_desktop_preferences(&prefs).unwrap();
    assert_eq!(
        Store::open(dir.path())
            .unwrap()
            .desktop_preferences()
            .unwrap()
            .update_channel,
        UpdateChannel::Rc
    );
    for value in [
        serde_json::json!(true),
        serde_json::json!(null),
        serde_json::json!("beta"),
        serde_json::json!("RC"),
    ] {
        let mut raw = serde_json::to_value(&prefs).unwrap();
        raw["update_channel"] = value;
        assert!(serde_json::from_value::<DesktopPreferences>(raw).is_err());
    }
}

#[test]
fn sha256sums_rejects_multibyte_utf8_crossing_byte_64_without_panicking() {
    let asset = "trogdor-0.2.0-linux-x86_64.tar.gz";
    // 4-byte UTF-8 sequence ('🔥') spanning bytes 63..67 -> offset 64 is mid-character.
    let span_4 = format!("{}🔥  {asset}\n", "a".repeat(63));
    assert!(Sha256Sums::parse(&span_4).is_err());
    // 2-byte UTF-8 sequence ('é') spanning bytes 63..65 -> offset 64 is mid-character.
    let span_2 = format!("{}é  {asset}\n", "a".repeat(63));
    assert!(Sha256Sums::parse(&span_2).is_err());
    // 3-byte UTF-8 sequence ('€') spanning bytes 62..65 -> offset 64 is mid-character.
    let span_3 = format!("{}€  {asset}\n", "a".repeat(62));
    assert!(Sha256Sums::parse(&span_3).is_err());
    // Non-ASCII character aligned before byte 64 still fails hex validation cleanly.
    let non_hex_aligned = format!("{}é{}  {asset}\n", "a".repeat(60), "b".repeat(2));
    assert!(Sha256Sums::parse(&non_hex_aligned).is_err());
}

#[test]
fn ed25519_sums_signature_verifies_and_rejects_tampered_missing_or_wrong_envelopes() {
    use base64::Engine as _;
    use ring::signature::KeyPair as _;

    assert!(!configured_release_verifying_keys().unwrap().is_empty());
    assert!(ReleaseVerifyingKey::new("../invalid", [0u8; 32]).is_err());

    let rng = ring::rand::SystemRandom::new();
    let pkcs8_a = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let kp_a = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8_a.as_ref()).unwrap();
    let mut pub_a = [0u8; 32];
    pub_a.copy_from_slice(kp_a.public_key().as_ref());

    let pkcs8_b = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let kp_b = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8_b.as_ref()).unwrap();
    let mut pub_b = [0u8; 32];
    pub_b.copy_from_slice(kp_b.public_key().as_ref());

    let pub_a_b64 = base64::engine::general_purpose::STANDARD.encode(pub_a);
    let pub_b_hex: String = pub_b.iter().map(|b| format!("{b:02x}")).collect();
    let rotation_keys = parse_release_verifying_keys(&format!(
        "trogdor-rel-old:{pub_a_b64}, trogdor-rel-new:{pub_b_hex}"
    ))
    .unwrap();
    assert_eq!(rotation_keys.len(), 2);

    let dir = tempfile::tempdir().unwrap();
    let asset_name = "trogdor-0.2.0-linux-x86_64.tar.gz";
    let archive_path = dir.path().join(asset_name);
    let archive_bytes = b"verified-linux-release-tarball";
    fs::write(&archive_path, archive_bytes).unwrap();
    let digest = sha256_hex(archive_bytes);
    let sums_text = format!("{digest}  {asset_name}\n");
    let sums_path = dir.path().join(SUMS_NAME);
    fs::write(&sums_path, &sums_text).unwrap();

    let sig_b = kp_b.sign(sums_text.as_bytes());
    let sig_b_b64 = base64::engine::general_purpose::STANDARD.encode(sig_b.as_ref());
    let valid_env = serde_json::json!({
        "v": 1,
        "alg": "Ed25519",
        "kid": "trogdor-rel-new",
        "sig": sig_b_b64,
    })
    .to_string();
    let sig_path = dir.path().join(SUMS_SIG_NAME);
    fs::write(&sig_path, &valid_env).unwrap();

    verify_sums_signature_with_keys(sums_text.as_bytes(), valid_env.as_bytes(), &rotation_keys)
        .unwrap();
    verify_staged_manifest_with_keys(
        &sums_path,
        &sig_path,
        &archive_path,
        asset_name,
        &rotation_keys,
    )
    .unwrap();

    // Missing SHA256SUMS.sig must fail closed.
    let missing_sig = dir.path().join("missing.sig");
    assert!(
        verify_staged_manifest_with_keys(
            &sums_path,
            &missing_sig,
            &archive_path,
            asset_name,
            &rotation_keys,
        )
        .is_err()
    );

    // Tampered SHA256SUMS with attacker archive digest must fail Ed25519 verification.
    let tampered_digest = sha256_hex(b"attacker-trojan-tarball");
    let tampered_sums = format!("{tampered_digest}  {asset_name}\n");
    assert!(
        verify_sums_signature_with_keys(
            tampered_sums.as_bytes(),
            valid_env.as_bytes(),
            &rotation_keys
        )
        .is_err()
    );

    // Tampered signature byte must fail closed.
    let mut flipped_sig = sig_b.as_ref().to_vec();
    flipped_sig[0] ^= 0x01;
    let bad_sig_env = serde_json::json!({
        "v": 1,
        "alg": "Ed25519",
        "kid": "trogdor-rel-new",
        "sig": base64::engine::general_purpose::STANDARD.encode(&flipped_sig),
    })
    .to_string();
    assert!(
        verify_sums_signature_with_keys(
            sums_text.as_bytes(),
            bad_sig_env.as_bytes(),
            &rotation_keys
        )
        .is_err()
    );

    // Wrong version, wrong alg, wrong/untrusted kid, key-confusion kid, and unknown JSON fields all fail closed.
    for hostile_env in [
        serde_json::json!({"v": 2, "alg": "Ed25519", "kid": "trogdor-rel-new", "sig": sig_b_b64}),
        serde_json::json!({"v": 0, "alg": "Ed25519", "kid": "trogdor-rel-new", "sig": sig_b_b64}),
        serde_json::json!({"v": 1, "alg": "none", "kid": "trogdor-rel-new", "sig": sig_b_b64}),
        serde_json::json!({"v": 1, "alg": "ed25519", "kid": "trogdor-rel-new", "sig": sig_b_b64}),
        serde_json::json!({"v": 1, "alg": "HS256", "kid": "trogdor-rel-new", "sig": sig_b_b64}),
        serde_json::json!({"v": 1, "alg": "Ed25519", "kid": "untrusted-key", "sig": sig_b_b64}),
        serde_json::json!({"v": 1, "alg": "Ed25519", "kid": "trogdor-rel-old", "sig": sig_b_b64}),
        serde_json::json!({"v": 1, "alg": "Ed25519", "kid": "../evil", "sig": sig_b_b64}),
        serde_json::json!({"v": 1, "alg": "Ed25519", "kid": "trogdor-rel-new", "sig": sig_b_b64, "extra": 1}),
    ] {
        let raw = hostile_env.to_string();
        assert!(
            verify_sums_signature_with_keys(sums_text.as_bytes(), raw.as_bytes(), &rotation_keys)
                .is_err(),
            "{raw}"
        );
    }

    #[cfg(unix)]
    {
        let linked_sig = dir.path().join("linked.sig");
        std::os::unix::fs::symlink(&sig_path, &linked_sig).unwrap();
        assert!(
            verify_staged_manifest_with_keys(
                &sums_path,
                &linked_sig,
                &archive_path,
                asset_name,
                &rotation_keys,
            )
            .is_err()
        );
    }
}

#[test]
fn codesign_metadata_and_designated_requirement_reject_adhoc_and_wrong_team() {
    assert_eq!(validate_apple_team_id("ABCDE12345").unwrap(), "ABCDE12345");
    for bad_team in [
        "",
        "short",
        "TOO_LONG_123",
        "abcde12345",
        "ABCDE-1234",
        "ABC\" or 1=1",
        "not set",
    ] {
        assert!(validate_apple_team_id(bad_team).is_err(), "{bad_team:?}");
        assert!(designated_requirement_for_team(bad_team).is_err());
    }
    let req = designated_requirement_for_team("TEAM123456").unwrap();
    assert_eq!(
        req,
        "anchor apple generic and identifier \"dev.trogdor.desktop\" and certificate leaf[subject.OU] = \"TEAM123456\""
    );

    let adhoc_stderr = "\
Executable=/Applications/Trogdor.app/Contents/MacOS/trogdor-desktop
Identifier=dev.trogdor.desktop
Format=app bundle with Mach-O thin (arm64)
CodeDirectory v=20400 size=512 flags=0x2(adhoc) hashes=12+3 location=embedded
Signature=adhoc
TeamIdentifier=not set
";
    let adhoc_meta = parse_codesign_metadata(adhoc_stderr).unwrap();
    assert!(adhoc_meta.is_adhoc);
    assert!(enforce_codesign_team(&adhoc_meta, "TEAM123456").is_err());

    let dev_cert_not_developer_id = "\
Identifier=dev.trogdor.desktop
Authority=Apple Development: Alice (TEAM123456)
TeamIdentifier=TEAM123456
";
    let dev_meta = parse_codesign_metadata(dev_cert_not_developer_id).unwrap();
    assert!(enforce_codesign_team(&dev_meta, "TEAM123456").is_err());

    let valid_developer_id = "\
Executable=/Applications/Trogdor.app/Contents/MacOS/trogdor-desktop
Identifier=dev.trogdor.desktop
Authority=Developer ID Application: Trogdor Release (TEAM123456)
Authority=Developer ID Certification Authority
Authority=Apple Root CA
TeamIdentifier=TEAM123456
";
    let valid_meta = parse_codesign_metadata(valid_developer_id).unwrap();
    enforce_codesign_team(&valid_meta, "TEAM123456").unwrap();
    assert!(enforce_codesign_team(&valid_meta, "OTHER99999").is_err());

    #[cfg(target_os = "macos")]
    {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let app = dir.path().canonicalize().unwrap().join("Trogdor.app");
            let macos = app.join("Contents/MacOS");
            fs::create_dir_all(&macos).unwrap();
            fs::write(
                app.join("Contents/Info.plist"),
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>dev.trogdor.desktop</string>
<key>CFBundleExecutable</key><string>trogdor-desktop</string>
</dict></plist>"#,
            )
            .unwrap();
            fs::copy("/usr/bin/true", macos.join("trogdor-desktop")).unwrap();
            let status = std::process::Command::new("/usr/bin/codesign")
                .args([
                    "--force",
                    "--sign",
                    "-",
                    "--identifier",
                    "dev.trogdor.desktop",
                ])
                .arg(&app)
                .status()
                .unwrap();
            assert!(status.success());
            assert!(trogdor::updater::verify_codesign(&app, None).await.is_err());
            assert!(
                trogdor::updater::verify_codesign(&app, Some(&app))
                    .await
                    .is_err()
            );
            assert!(
                trogdor::updater::verify_codesign_for_team(&app, "TEAM123456")
                    .await
                    .is_err()
            );
        });
    }
}
