//! Read-only discovery. Import never executes Crew's templates or native settings.
use crate::{model::*, profiles, store::Store};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Harness {
    pub name: String,
    pub installed: bool,
    pub supported: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Candidate {
    pub key: String,
    pub suggested_name: String,
    pub provider: Provider,
    pub origin: String,
    pub credentials_present: bool,
    pub health: String,
    pub active_preference: bool,
    pub strategy: Option<Strategy>,
    // Never accept paths from serialized reports: import rescans by key.
    #[serde(skip)]
    root: PathBuf,
    #[serde(skip)]
    quota: Option<(f64, Option<i64>)>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Discovery {
    pub harnesses: Vec<Harness>,
    pub accounts: Vec<Candidate>,
    pub notices: Vec<String>,
}
pub fn locations() -> Result<(PathBuf, PathBuf)> {
    let home = directories_next::BaseDirs::new()
        .context("Cannot find your home directory.")?
        .home_dir()
        .to_path_buf();
    let config = std::env::var_os("CREW_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config"))
                .join("crew")
        });
    Ok((home, config))
}
pub fn scan_default() -> Result<Discovery> {
    let (home, config) = locations()?;
    scan(&home, &config)
}
fn credential(provider: Provider) -> &'static str {
    match provider {
        Provider::Codex => "auth.json",
        Provider::Claude => ".credentials.json",
        Provider::Antigravity => ".gemini/antigravity-cli/antigravity-oauth-token",
    }
}
fn confined_root(home: &Path, root: &Path, provider: Provider) -> Result<PathBuf> {
    let canonical = root
        .canonicalize()
        .context("Profile directory is unavailable.")?;
    if provider == Provider::Antigravity {
        let managed = canonical.parent() == Some(home.join(".crew-homes").as_path())
            && canonical
                .file_name()
                .and_then(|s| s.to_str())
                .and_then(|s| s.strip_prefix("antigravity-"))
                .is_some_and(|s| slug(s).is_ok());
        ensure!(
            canonical == home || managed,
            "Antigravity profile left the expected account directories."
        );
        return Ok(canonical);
    }
    let name = canonical
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let expected = name == format!(".{provider}")
        || name
            .strip_prefix(&format!(".{provider}-"))
            .is_some_and(|s| slug(s).is_ok());
    ensure!(
        canonical.parent() == Some(home) && canonical.is_dir() && expected,
        "Profile alias does not target an expected provider directory."
    );
    Ok(canonical)
}
fn present(root: &Path, provider: Provider) -> bool {
    fs::symlink_metadata(root.join(credential(provider))).is_ok_and(|m| {
        m.is_file() && !profiles::is_link(&m) && m.len() > 0 && m.len() <= 1024 * 1024
    })
}
fn slug(raw: &str) -> Result<String> {
    ensure!(
        !raw.is_empty()
            && raw.len() <= 64
            && raw.as_bytes()[0].is_ascii_alphanumeric()
            && raw
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
        "Invalid Crew account identifier."
    );
    Ok(raw.to_ascii_lowercase())
}
pub fn scan(home: &Path, config: &Path) -> Result<Discovery> {
    let home = home
        .canonicalize()
        .context("Home directory is unavailable.")?;
    let mut report = Discovery::default();
    for provider in Provider::ALL {
        report.harnesses.push(Harness {
            name: provider.to_string(),
            installed: profiles::executable(provider).is_ok(),
            supported: true,
        });
    }
    // Detect known unsupported harnesses without running any discovered executable.
    for name in ["gemini", "opencode", "grok", "pi", "aider"] {
        let installed = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .filter(|p| p.is_absolute())
            .any(|p| {
                p.join(name).is_file()
                    || (cfg!(windows)
                        && ["exe", "cmd"]
                            .iter()
                            .any(|ext| p.join(format!("{name}.{ext}")).is_file()))
            });
        if installed {
            report.harnesses.push(Harness {
                name: name.into(),
                installed,
                supported: false,
            });
        }
    }
    let mut roots = BTreeSet::new();
    let active: std::collections::BTreeMap<String, String> = profiles::read_bounded(
        &home.join(".config/crew/active-accounts/state.json"),
        64 * 1024,
    )
    .ok()
    .and_then(|b| serde_json::from_slice(&b).ok())
    .unwrap_or_default();
    let desktop = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/com.openasocket.crew")
    } else if cfg!(windows) {
        home.join("AppData/Local/com.openasocket.crew")
    } else {
        home.join(".local/share/com.openasocket.crew")
    };
    let mut ledgers = vec![config.join("ledger.db")];
    if desktop != config {
        ledgers.push(desktop.join("ledger.db"));
    }
    for ledger in ledgers.into_iter().filter(|p| p.exists()) {
        let rows = (|| -> Result<Vec<Candidate>> {
            for ancestor in ledger.ancestors() {
                if let Ok(m) = fs::symlink_metadata(ancestor) {
                    ensure!(!profiles::is_link(&m), "Crew ledger path contains a link.");
                }
            }
            for suffix in ["-wal", "-shm"] {
                let path = PathBuf::from(format!("{}{suffix}", ledger.display()));
                if let Ok(m) = fs::symlink_metadata(path) {
                    ensure!(
                        !profiles::is_link(&m) && m.is_file(),
                        "Unsafe Crew ledger sidecar."
                    );
                }
            }
            let conn = Connection::open_with_flags(
                &ledger,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            conn.busy_timeout(Duration::from_millis(750))?;
            conn.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
            let kind: String = conn.query_row(
                "SELECT type FROM sqlite_master WHERE name='account_profiles'",
                [],
                |r| r.get(0),
            )?;
            ensure!(kind == "table", "Unsupported Crew registry schema.");
            let mut stmt = conn.prepare("SELECT substr(profile_id,1,65),substr(harness_type,1,32),substr(health_status,1,32),substr(routing_strategy,1,32),quota_used_pct,reset_at_ms FROM account_profiles LIMIT 201")?;
            let raw = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, f64>(4)?,
                        r.get::<_, Option<i64>>(5)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            ensure!(raw.len() <= 200, "Crew registry exceeds 200 accounts.");
            let mut found = vec![];
            for (id, harness, health, strategy, pct, reset) in raw {
                let Ok(provider) = harness.parse::<Provider>() else {
                    continue;
                };
                let id = slug(&id)?;
                ensure!(
                    [
                        "healthy",
                        "cooldown",
                        "quota_exhausted",
                        "auth_required",
                        "disabled"
                    ]
                    .contains(&health.as_str()),
                    "Unsupported Crew health state."
                );
                ensure!(
                    pct.is_finite() && (0.0..=100.0).contains(&pct) && reset.is_none_or(|t| t > 0),
                    "Invalid Crew quota state."
                );
                let bare = crate::crew::strip_harness_prefixes(provider.as_str(), &id);
                let candidates: Vec<String> = if provider == Provider::Antigravity {
                    if bare == "local" {
                        vec![".".into()]
                    } else {
                        vec![
                            format!(".crew-homes/antigravity-{bare}"),
                            format!(".crew-homes/antigravity-antigravity-{bare}"),
                            format!(".crew-homes/antigravity-antigravity-antigravity-{bare}"),
                        ]
                    }
                } else if bare == "local" {
                    vec![format!(".{provider}")]
                } else {
                    vec![
                        format!(".{provider}-{bare}"),
                        format!(".{provider}-{provider}-{bare}"),
                        format!(".{provider}-{provider}-{provider}-{bare}"),
                    ]
                };
                let resolved = candidates
                    .iter()
                    .find_map(|rel| confined_root(&home, &home.join(rel), provider).ok());
                let Some(root) = resolved else {
                    report.notices.push(format!(
                        "A {provider} Crew profile is missing or outside your home; it was skipped."
                    ));
                    continue;
                };
                let name = format!("crew-{provider}-{}", bare.replace(['.', '_'], "-"));
                let name = name.chars().take(48).collect();
                found.push(Candidate {
                    key: format!("crew:{provider}:{id}"),
                    suggested_name: name,
                    provider,
                    origin: "Crew".into(),
                    credentials_present: present(&root, provider),
                    root,
                    health,
                    active_preference: active
                        .get(provider.as_str())
                        .is_some_and(|v| v.to_ascii_lowercase() == id),
                    strategy: match strategy.as_str() {
                        "capacity_least_used" => Some(Strategy::LeastUsed),
                        "fill_then_switch" => Some(Strategy::FillThenSwitch),
                        "round_robin" => Some(Strategy::RoundRobin),
                        _ => None,
                    },
                    quota: Some((pct, reset)),
                });
            }
            Ok(found)
        })();
        match rows { Ok(rows) => {for row in rows {if roots.insert((row.provider,row.root.clone())) {report.accounts.push(row);}}}, Err(_) => report.notices.push("Crew registry could not be read safely. Native profile discovery still works; update Crew or select another Crew directory.".into()) }
    }
    // Native and orphaned managed directories are bounded, metadata-only candidates.
    let mut entries = fs::read_dir(&home)?
        .take(4097)
        .collect::<std::io::Result<Vec<_>>>()?;
    ensure!(
        entries.len() <= 4096,
        "Home scan exceeds 4096 entries. Use Crew registry discovery from a smaller home."
    );
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        for provider in Provider::ALL {
            let native = name == format!(".{provider}");
            let managed = name
                .strip_prefix(&format!(".{provider}-"))
                .filter(|s| slug(s).is_ok());
            if !native && managed.is_none() {
                continue;
            }
            let Ok(root) = confined_root(&home, &entry.path(), provider) else {
                continue;
            };
            if roots.contains(&(provider, root.clone())) || !present(&root, provider) {
                continue;
            }
            roots.insert((provider, root.clone()));
            let raw_id = managed.unwrap_or("local").to_ascii_lowercase();
            let bare = crate::crew::strip_harness_prefixes(provider.as_str(), &raw_id);
            report.accounts.push(Candidate {
                key: format!("profile:{provider}:{bare}"),
                suggested_name: format!("{provider}-{}", bare.replace(['.', '_'], "-"))
                    .chars()
                    .take(48)
                    .collect(),
                provider,
                origin: if native {
                    "Native CLI"
                } else {
                    "Managed directory"
                }
                .into(),
                credentials_present: true,
                health: "unverified".into(),
                active_preference: false,
                strategy: None,
                root,
                quota: None,
            });
            ensure!(
                report.accounts.len() <= 200,
                "Discovery exceeds 200 accounts. Use a smaller source directory."
            );
        }
    }
    let mut agy_roots = vec![("local".to_string(), home.clone())];
    if let Ok(entries) = fs::read_dir(home.join(".crew-homes")) {
        for entry in entries.take(201).flatten() {
            if let Some(id) = entry
                .file_name()
                .to_str()
                .and_then(|s| s.strip_prefix("antigravity-"))
                .filter(|s| slug(s).is_ok())
            {
                agy_roots.push((id.to_string(), entry.path()));
            }
        }
    }
    for (id, path) in agy_roots {
        let provider = Provider::Antigravity;
        let Ok(root) = confined_root(&home, &path, provider) else {
            continue;
        };
        if !present(&root, provider) || !roots.insert((provider, root.clone())) {
            continue;
        }
        let bare = crate::crew::strip_harness_prefixes("antigravity", &id);
        report.accounts.push(Candidate {
            key: format!("profile:antigravity:{bare}"),
            suggested_name: format!("antigravity-{}", bare.replace(['.', '_'], "-"))
                .chars()
                .take(48)
                .collect(),
            provider,
            origin: "Native Antigravity profile".into(),
            credentials_present: true,
            health: "unverified".into(),
            active_preference: false,
            strategy: None,
            root,
            quota: None,
        });
    }
    report.accounts.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(report)
}

#[derive(Debug, Serialize)]
pub struct ImportReceipt {
    pub account: String,
    pub already_imported: bool,
    pub credentials_copied: bool,
}
pub fn import_default(
    store: &Store,
    key: &str,
    name: Option<&str>,
    budget: Option<u64>,
) -> Result<ImportReceipt> {
    let (home, config) = locations()?;
    import(store, &home, &config, key, name, budget)
}
pub fn import(
    store: &Store,
    home: &Path,
    config: &Path,
    key: &str,
    name: Option<&str>,
    budget: Option<u64>,
) -> Result<ImportReceipt> {
    store.require_live()?;
    ensure!(key.len() <= 100, "Invalid discovery key.");
    ensure!(
        budget.is_none_or(|n| n > 0 && n <= 1_000_000_000_000),
        "Budget must be between 1 and one trillion."
    );
    let report = scan(home, config)?;
    let source = report
        .accounts
        .into_iter()
        .find(|a| a.key == key)
        .context("Account is no longer available. Scan again.")?;
    let id = name.unwrap_or(&source.suggested_name);
    validate_id(id)?;
    // Canonical source identity survives registry aliases and --crew-dir changes.
    let identity = format!("{}:{}", source.provider, source.root.display());
    let conn = store.connect()?;
    if let Some(existing) = conn
        .query_row(
            "SELECT account_id FROM imports WHERE source=?1",
            [&identity],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        return Ok(ImportReceipt {
            account: existing,
            already_imported: true,
            credentials_copied: false,
        });
    }
    drop(conn);
    let auth_path = source.root.join(credential(source.provider));
    let auth_exists = match fs::symlink_metadata(&auth_path) {
        Ok(m) => {
            ensure!(
                m.is_file() && !profiles::is_link(&m),
                "Credential file must be a regular file, not a link."
            );
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => anyhow::bail!("Credential file cannot be inspected safely."),
    };
    let bytes = if auth_exists {
        let bytes = profiles::read_bounded(&auth_path, 1024 * 1024).context(
            "Credential file cannot be safely imported. Sign in to a new profile instead.",
        )?;
        let json: serde_json::Value = serde_json::from_slice(&bytes)
            .context("Credential file is not valid JSON. Sign in again.")?;
        ensure!(json.is_object(), "Credential file must be a JSON object.");
        Some(bytes)
    } else {
        None
    };
    let profiles_dir = store.root.join("profiles");
    profiles::private_dir(&profiles_dir)?;
    struct Staging(Option<PathBuf>);
    impl Drop for Staging {
        fn drop(&mut self) {
            if let Some(path) = &self.0 {
                let _ = fs::remove_dir_all(path);
            }
        }
    }
    let staging = profiles_dir.join(format!(".import-{}", uuid::Uuid::new_v4()));
    profiles::private_dir(&staging)?;
    let mut guard = Staging(Some(staging.clone()));
    if let Some(bytes) = &bytes {
        let auth = staging.join(credential(source.provider));
        profiles::private_dir(auth.parent().unwrap())?;
        profiles::write_private_new(&auth, bytes)?;
    }
    // Read source usage and sync the private staging files before holding SQLite's
    // global writer lock. A conservative baseline avoids resetting daily usage.
    let mut usage = crate::provider::scan_usage(&source.root, source.provider, crate::now_ms())
        .unwrap_or_default();
    if !usage.complete {
        let log_name = match source.provider {
            Provider::Codex => "sessions",
            Provider::Claude => "projects",
            Provider::Antigravity => ".gemini/antigravity-cli/brain",
        };
        let shared = home
            .canonicalize()?
            .join(".config/crew/shared-state")
            .join(source.provider.as_str());
        if source
            .root
            .join(log_name)
            .canonicalize()
            .is_ok_and(|p| p == shared.join(log_name))
        {
            usage = crate::provider::scan_usage(&shared, source.provider, crate::now_ms())
                .unwrap_or_default();
        }
    }
    let baseline = crate::provider::ImportUsage {
        expires_at_ms: crate::now_ms() + 86_400_000,
        tokens: usage.tokens_24h,
        complete: usage.complete,
    };
    profiles::write_private_new(
        &staging.join("imported-usage.json"),
        &serde_json::to_vec(&baseline)?,
    )?;
    profiles::write_private_new(&staging.join(".trogdor-import"), identity.as_bytes())?;
    let mut conn = store.connect()?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(existing) = tx
        .query_row(
            "SELECT account_id FROM imports WHERE source=?1",
            [&identity],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        return Ok(ImportReceipt {
            account: existing,
            already_imported: true,
            credentials_copied: false,
        });
    }
    let count: usize = tx.query_row("SELECT COUNT(*) FROM accounts WHERE NOT EXISTS (SELECT 1 FROM removed_accounts WHERE key='private:'||accounts.provider||':'||accounts.id)", [], |r| r.get(0))?;
    ensure!(count < 20, "Trogdor supports 20 accounts.");
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM accounts WHERE id=?1)",
        [id],
        |r| r.get(0),
    )?;
    ensure!(
        !exists,
        "Account name is already in use. Choose a different import name."
    );
    let dest = profiles_dir.join(id);
    if fs::symlink_metadata(&dest).is_ok() {
        ensure!(
            !profiles::is_link(&fs::symlink_metadata(&dest)?),
            "Import destination is a link."
        );
        let marker = profiles::read_bounded(&dest.join(".trogdor-import"), 2048)
            .context("An existing profile folder blocks this import. Choose another name.")?;
        ensure!(
            marker == identity.as_bytes(),
            "Import destination belongs to another source."
        );
        if let Some(bytes) = &bytes {
            ensure!(
                profiles::read_bounded(&dest.join(credential(source.provider)), 1024 * 1024)?
                    == *bytes,
                "Credentials changed after an interrupted import. Choose a new name."
            );
        } else {
            ensure!(
                fs::symlink_metadata(dest.join(credential(source.provider)))
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
                "Unexpected credentials in an interrupted import."
            );
        }
        // A promoted directory includes this marker before any DB commit.
        let _: crate::provider::ImportUsage = serde_json::from_slice(&profiles::read_bounded(
            &dest.join("imported-usage.json"),
            4096,
        )?)?;
    } else {
        fs::rename(&staging, &dest)?;
        guard.0 = None;
    }
    // Codex's live quota probe validates copied credentials before routing.
    // Other copied credentials are unverified until their native quota probe succeeds.
    let authenticated =
        source.provider == Provider::Codex && bytes.is_some() && source.health != "auth_required";
    tx.execute("INSERT INTO accounts(id,provider,enabled,daily_limit,authenticated) VALUES(?1,?2,?3,?4,?5)",params![id,source.provider.as_str(),source.health != "disabled",budget.map(|n|n as i64),authenticated])?;
    if let Some((pct, reset)) = source.quota {
        let mut observation = Observation::unknown(
            crate::now_ms(),
            "Imported Crew state; refresh for current capacity. Credential presence is not a live sign-in check.",
        );
        observation.source = "crew_import".into();
        observation.windows.push(QuotaWindow {
            key: "crew-cached".into(),
            label: "Crew cached allowance".into(),
            used_pct: if matches!(source.health.as_str(), "cooldown" | "quota_exhausted") {
                100.0
            } else {
                pct
            },
            resets_at_ms: reset,
        });
        tx.execute(
            "INSERT INTO observations VALUES(?1,?2)",
            params![id, serde_json::to_string(&observation)?],
        )?;
    }
    // Preserve Crew's strategy only for an empty destination, never overwrite user policy.
    if count == 0
        && let Some(strategy) = source.strategy
    {
        let body: String =
            tx.query_row("SELECT body FROM settings WHERE id=1", [], |r| r.get(0))?;
        let mut policy: Policy = serde_json::from_str(&body)?;
        policy.strategy = strategy;
        tx.execute(
            "UPDATE settings SET body=?1 WHERE id=1",
            [serde_json::to_string(&policy)?],
        )?;
    }
    if source.active_preference {
        tx.execute(
            "INSERT OR IGNORE INTO metadata(name,value) VALUES(?1,?2)",
            params![format!("next_{}", source.provider.as_str()), id],
        )?;
    }
    tx.execute("INSERT INTO imports VALUES(?1,?2)", params![identity, id])?;
    tx.commit()?;
    Ok(ImportReceipt {
        account: id.into(),
        already_imported: false,
        credentials_copied: bytes.is_some(),
    })
}
