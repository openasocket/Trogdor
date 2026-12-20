use crate::{model::*, profiles};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug, Clone)]
pub struct Store {
    pub root: PathBuf,
}
#[derive(Debug)]
pub struct RouteUnavailable(pub String);
impl std::fmt::Display for RouteUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for RouteUnavailable {}
impl Store {
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root = std::path::absolute(root.as_ref())?;
        profiles::private_dir(&root)?;
        for name in [
            "state.sqlite3",
            "state.sqlite3-wal",
            "state.sqlite3-shm",
            "monitor.lock",
        ] {
            if let Ok(m) = fs::symlink_metadata(root.join(name)) {
                ensure!(!profiles::is_link(&m), "Unsafe link in Trogdor storage.");
            }
        }
        let store = Self { root };
        let conn = store.connect()?;
        let version: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        ensure!(
            version <= 1,
            "This account store needs a newer version of Trogdor."
        );
        conn.execute_batch("PRAGMA journal_mode=WAL;
          CREATE TABLE IF NOT EXISTS accounts(id TEXT PRIMARY KEY, provider TEXT NOT NULL, enabled INTEGER NOT NULL, daily_limit INTEGER, authenticated INTEGER NOT NULL DEFAULT 0, last_launch INTEGER NOT NULL DEFAULT 0);
          CREATE TABLE IF NOT EXISTS observations(account_id TEXT PRIMARY KEY REFERENCES accounts(id), body TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS settings(id INTEGER PRIMARY KEY CHECK(id=1), body TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS active(provider TEXT PRIMARY KEY, account_id TEXT REFERENCES accounts(id));
          CREATE TABLE IF NOT EXISTS events(id INTEGER PRIMARY KEY, body TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS service(id INTEGER PRIMARY KEY CHECK(id=1), seen INTEGER);
          CREATE TABLE IF NOT EXISTS metadata(name TEXT PRIMARY KEY, value TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS leases(id TEXT PRIMARY KEY, account_id TEXT NOT NULL REFERENCES accounts(id), expires INTEGER NOT NULL);
          CREATE INDEX IF NOT EXISTS leases_expiry ON leases(expires);
          CREATE TABLE IF NOT EXISTS imports(source TEXT PRIMARY KEY, account_id TEXT NOT NULL UNIQUE REFERENCES accounts(id));
          CREATE TABLE IF NOT EXISTS conversations(id TEXT PRIMARY KEY, body TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS removed_accounts(key TEXT PRIMARY KEY);")?;
        conn.execute_batch("CREATE TABLE IF NOT EXISTS conversation_handoffs(id TEXT PRIMARY KEY, at_ms INTEGER NOT NULL, body TEXT NOT NULL);
          CREATE INDEX IF NOT EXISTS conversation_handoffs_recent ON conversation_handoffs(at_ms DESC, id DESC);
          CREATE TABLE IF NOT EXISTS quota_cache(account_key TEXT PRIMARY KEY, body TEXT NOT NULL);")?;
        let has_auth: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('accounts') WHERE name='authenticated')",
            [],
            |r| r.get(0),
        )?;
        if !has_auth {
            conn.execute_batch(
                "ALTER TABLE accounts ADD COLUMN authenticated INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
        conn.execute_batch("PRAGMA user_version=1;")?;
        conn.execute(
            "INSERT OR IGNORE INTO settings VALUES(1,?1)",
            [serde_json::to_string(&Policy::default())?],
        )?;
        Ok(store)
    }
    pub(crate) fn connect(&self) -> Result<Connection> {
        for name in ["state.sqlite3", "state.sqlite3-wal", "state.sqlite3-shm"] {
            if let Ok(m) = fs::symlink_metadata(self.root.join(name)) {
                ensure!(!profiles::is_link(&m), "Unsafe link in Trogdor storage.");
            }
        }
        let conn = Connection::open(self.root.join("state.sqlite3"))?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA foreign_keys=ON;")?;
        Ok(conn)
    }
    pub fn add(&self, provider: Provider, id: &str, daily_limit: Option<u64>) -> Result<Account> {
        self.add_with_post_profile(provider, id, daily_limit, |profile_root| {
            if provider == Provider::Antigravity {
                profiles::ensure_isolated_keychain(profile_root, None)?;
            }
            Ok(())
        })
    }
    fn add_with_post_profile(
        &self,
        provider: Provider,
        id: &str,
        daily_limit: Option<u64>,
        post_profile: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<Account> {
        validate_id(id)?;
        ensure!(
            daily_limit.is_none_or(|n| n > 0 && n <= 1_000_000_000_000),
            "Daily token budget must be between 1 and one trillion."
        );
        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let soft_removed: bool = tx.query_row(
            "SELECT EXISTS(
                 SELECT 1 FROM removed_accounts
                 WHERE key = 'private:' || ?1 || ':' || ?2
                    OR EXISTS(
                        SELECT 1 FROM accounts a
                        WHERE a.id = ?2
                          AND removed_accounts.key = 'private:' || a.provider || ':' || a.id
                    )
             )",
            params![provider.as_str(), id],
            |r| r.get(0),
        )?;
        ensure!(
            !soft_removed,
            "Account '{id}' is in Removed accounts. Open Removed on the Accounts screen to restore it, or choose a different name."
        );
        let n: usize = tx.query_row("SELECT COUNT(*) FROM accounts WHERE NOT EXISTS (SELECT 1 FROM removed_accounts WHERE key='private:'||accounts.provider||':'||accounts.id)", [], |r| r.get(0))?;
        ensure!(n < 20, "This version supports up to 20 accounts.");
        let account = Account {
            id: id.into(),
            provider,
            enabled: true,
            daily_token_limit: daily_limit,
            authenticated: false,
        };
        let profiles_dir = self.root.join("profiles");
        profiles::private_dir(&profiles_dir)?;
        let profile_root = profiles_dir.join(id);
        ensure!(
            fs::symlink_metadata(&profile_root)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
            "A profile folder already uses that name. Retry its import or choose another name; existing credentials were not adopted."
        );
        tx.execute(
            "INSERT INTO accounts(id,provider,enabled,daily_limit) VALUES(?1,?2,1,?3)",
            params![id, provider.as_str(), daily_limit.map(|n| n as i64)],
        )
        .context("That account name already exists. Choose another name.")?;
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&profile_root).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                anyhow::anyhow!(
                    "A profile folder already uses that name. Retry its import or choose another name; existing credentials were not adopted."
                )
            } else {
                anyhow::Error::new(e)
            }
        })?;
        let finish = || -> Result<()> {
            let meta = fs::symlink_metadata(&profile_root)?;
            ensure!(
                !profiles::is_link(&meta) && meta.is_dir(),
                "Profile storage must not be a symbolic link."
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&profile_root, fs::Permissions::from_mode(0o700))?;
            }
            post_profile(&profile_root)?;
            tx.commit()?;
            Ok(())
        };
        if let Err(err) = finish() {
            if fs::symlink_metadata(&profile_root)
                .is_ok_and(|m| !profiles::is_link(&m) && m.is_dir())
            {
                #[cfg(target_os = "macos")]
                profiles::delete_isolated_keychain_passphrase(&profile_root);
                let _ = fs::remove_dir_all(&profile_root);
            }
            return Err(err);
        }
        Ok(account)
    }
    pub fn accounts(&self) -> Result<Vec<Account>> {
        read_accounts(&self.connect()?)
    }
    pub fn is_demo(&self) -> Result<bool> {
        Ok(self.connect()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM metadata WHERE name='demo' AND value='true')",
            [],
            |r| r.get(0),
        )?)
    }
    /// Separate from appearance saves so a late volume/theme save cannot undo a mode change.
    pub fn routing_mode(&self) -> Result<Option<RoutingMode>> {
        let raw: Option<String> = self
            .connect()?
            .query_row(
                "SELECT substr(value,1,65) FROM metadata WHERE name='routing-mode'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        raw.map(|s| {
            serde_json::from_str(&s)
                .context("Saved routing mode is invalid. Choose a routing mode in Settings.")
        })
        .transpose()
    }
    pub fn save_routing_mode(&self, mode: RoutingMode) -> Result<()> {
        self.connect()?.execute(
            "INSERT OR REPLACE INTO metadata(name,value) VALUES('routing-mode',?1)",
            [serde_json::to_string(&mode)?],
        )?;
        Ok(())
    }
    pub fn desktop_preferences(&self) -> Result<DesktopPreferences> {
        let raw: Option<String> = self
            .connect()?
            .query_row(
                "SELECT substr(value,1,4097) FROM metadata WHERE name='desktop-preferences'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        match raw {
            None => Ok(DesktopPreferences::default()),
            Some(raw) => {
                ensure!(raw.len() <= 4096, "Appearance preferences are too large.");
                let preferences: DesktopPreferences =
                    serde_json::from_str(&raw).context("Desktop preferences could not be read.")?;
                preferences.validate()?;
                Ok(preferences)
            }
        }
    }
    pub fn save_desktop_preferences(&self, preferences: &DesktopPreferences) -> Result<()> {
        preferences.validate()?;
        let body = serde_json::to_string(preferences)?;
        ensure!(body.len() <= 4096, "Appearance preferences are too large.");
        self.connect()?.execute(
            "INSERT INTO metadata(name,value) VALUES('desktop-preferences',?1) ON CONFLICT(name) DO UPDATE SET value=excluded.value",
            [body],
        )?;
        Ok(())
    }
    pub fn load_reset_tracker_cache(&self) -> Result<crate::resets::ResetTrackerCache> {
        let raw: Option<String> = self
            .connect()?
            .query_row(
                "SELECT substr(value,1,262145) FROM metadata WHERE name='reset-tracker-cache'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        match raw {
            None => Ok(crate::resets::ResetTrackerCache::default()),
            Some(raw) => {
                ensure!(raw.len() <= 262_144, "Reset tracker cache is too large.");
                let cache: crate::resets::ResetTrackerCache =
                    serde_json::from_str(&raw).context("Reset tracker cache could not be read.")?;
                cache.validate()?;
                Ok(cache)
            }
        }
    }
    pub fn save_reset_tracker_cache(&self, cache: &crate::resets::ResetTrackerCache) -> Result<()> {
        cache.validate()?;
        let body = serde_json::to_string(cache)?;
        ensure!(body.len() <= 262_144, "Reset tracker cache is too large.");
        self.connect()?.execute(
            "INSERT INTO metadata(name,value) VALUES('reset-tracker-cache',?1) ON CONFLICT(name) DO UPDATE SET value=excluded.value",
            [body],
        )?;
        Ok(())
    }
    pub fn load_quota_cache(
        &self,
    ) -> Result<std::collections::BTreeMap<String, crate::quota::PersistedQuota>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT substr(account_key, 1, 257), substr(body, 1, 16385) FROM quota_cache ORDER BY account_key LIMIT 200",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = std::collections::BTreeMap::new();
        for row in rows {
            let Ok((key, raw)) = row else {
                continue;
            };
            if raw.len() > 16384 || key.is_empty() || key.len() > 256 {
                continue;
            }
            if let Ok(entry) = serde_json::from_str::<crate::quota::PersistedQuota>(&raw) {
                out.insert(key, entry);
            }
        }
        Ok(out)
    }
    pub fn save_quota_cache(
        &self,
        cache: &std::collections::BTreeMap<String, crate::quota::PersistedQuota>,
    ) -> Result<()> {
        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM quota_cache", [])?;
        for (key, entry) in cache.iter().take(200) {
            if key.is_empty() || key.len() > 256 {
                continue;
            }
            let body = serde_json::to_string(entry)?;
            if body.len() <= 16384 {
                tx.execute(
                    "INSERT INTO quota_cache(account_key, body) VALUES(?1, ?2)",
                    params![key, body],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }
    pub fn mark_demo(&self) -> Result<()> {
        self.connect()?
            .execute("INSERT OR REPLACE INTO metadata VALUES('demo','true')", [])?;
        Ok(())
    }
    /// True only when the store has never held accounts (including soft-removed accounts),
    /// events, conversations, or imports. Prevents `--demo` from poisoning a live data dir.
    pub fn is_fresh_empty(&self) -> Result<bool> {
        let conn = self.connect()?;
        for table in [
            "accounts",
            "removed_accounts",
            "events",
            "conversations",
            "imports",
        ] {
            let count: i64 =
                conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?;
            if count > 0 {
                return Ok(false);
            }
        }
        Ok(true)
    }
    pub fn require_live(&self) -> Result<()> {
        ensure!(
            !self.is_demo()?,
            "This is a demonstration store. Use a separate data directory for real accounts."
        );
        Ok(())
    }
    pub fn set_authenticated(&self, id: &str, authenticated: bool) -> Result<()> {
        self.require_live()?;
        validate_id(id)?;
        ensure!(
            self.connect()?.execute(
                "UPDATE accounts SET authenticated=?1 WHERE id=?2",
                params![authenticated, id]
            )? == 1,
            "Account not found."
        );
        Ok(())
    }
    pub fn mark_authenticated(&self, id: &str) -> Result<()> {
        self.set_authenticated(id, true)
    }
    pub fn account(&self, id: &str) -> Result<Account> {
        validate_id(id)?;
        self.accounts()?
            .into_iter()
            .find(|a| a.id == id)
            .context("Account not found. Run trogdor status to list accounts.")
    }
    pub fn policy(&self) -> Result<Policy> {
        read_policy(&self.connect()?)
    }
    pub fn set_policy(&self, policy: &Policy) -> Result<()> {
        self.update_policy(|current| {
            *current = policy.clone();
            Ok(())
        })
        .map(|_| ())
    }
    /// Read and apply a field edit under the same lock so concurrent clients
    /// preserve each other's unrelated settings.
    pub fn update_policy(&self, edit: impl FnOnce(&mut Policy) -> Result<()>) -> Result<Policy> {
        self.require_live()?;
        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut policy = read_policy(&tx)?;
        edit(&mut policy)?;
        policy.validate()?;
        let body = serde_json::to_string(&policy)?;
        ensure!(
            body.len() <= MAX_POLICY_BODY_BYTES,
            "Routing policy exceeds the 64 KiB storage limit."
        );
        tx.execute("UPDATE settings SET body=?1 WHERE id=1", [body])?;
        tx.commit()?;
        Ok(policy)
    }
    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        self.require_live()?;
        validate_id(id)?;
        ensure!(
            self.connect()?.execute(
                "UPDATE accounts SET enabled=?1 WHERE id=?2",
                params![enabled, id]
            )? == 1,
            "Account not found."
        );
        Ok(())
    }
    pub fn set_budget(&self, id: &str, limit: u64) -> Result<()> {
        self.require_live()?;
        validate_id(id)?;
        ensure!(
            (1..=1_000_000_000_000).contains(&limit),
            "Daily token budget must be between 1 and one trillion."
        );
        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            tx.execute(
                "UPDATE accounts SET daily_limit=?1 WHERE id=?2",
                params![limit as i64, id]
            )? == 1,
            "Account not found."
        );
        if let Some(mut o) = read_observation(&tx, id)? {
            o.quota_complete = false;
            o.observed_at_ms = o.observed_at_ms.max(crate::now_ms());
            if o.usage_complete {
                o.windows.retain(|w| w.key != "local-daily");
                o.windows.push(QuotaWindow {
                    key: "local-daily".into(),
                    label: "Your rolling 24h token budget".into(),
                    used_pct: (o.tokens_24h as f64 / limit as f64 * 100.).min(100.),
                    resets_at_ms: None,
                });
            }
            o.note = Some("Daily budget changed. Refresh before automatic routing.".into());
            o.validate()?;
            tx.execute(
                "UPDATE observations SET body=?1 WHERE account_id=?2",
                params![serde_json::to_string(&o)?, id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn observe(&self, id: &str, observation: &Observation) -> Result<()> {
        validate_id(id)?;
        observation.validate()?;
        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut merged = observation.clone();
        let limit: Option<i64> =
            tx.query_row("SELECT daily_limit FROM accounts WHERE id=?1", [id], |r| {
                r.get(0)
            })?;
        if let Some(limit) = limit {
            if merged.usage_complete {
                merged.windows.retain(|w| w.key != "local-daily");
                merged.windows.push(QuotaWindow {
                    key: "local-daily".into(),
                    label: "Your rolling 24h token budget".into(),
                    used_pct: (merged.tokens_24h as f64 / limit as f64 * 100.).min(100.),
                    resets_at_ms: None,
                });
            } else {
                merged.quota_complete = false;
            }
        }
        if let Some(previous) = read_observation(&tx, id)? {
            // Concurrent refresh completion must never move observation time backward.
            if previous.observed_at_ms > observation.observed_at_ms {
                return Ok(());
            }
            for window in previous.windows {
                let unexpired_import = window.key == "crew-cached"
                    && observation.source != "provider_rate_limits"
                    && window
                        .resets_at_ms
                        .is_none_or(|r| r > observation.observed_at_ms);
                if (!merged.quota_complete || unexpired_import)
                    && !merged.windows.iter().any(|w| w.key == window.key)
                {
                    merged.windows.push(window);
                }
            }
        }
        merged.validate()?;
        tx.execute("INSERT INTO observations VALUES(?1,?2) ON CONFLICT(account_id) DO UPDATE SET body=excluded.body", params![id, serde_json::to_string(&merged)?])?;
        tx.commit()?;
        Ok(())
    }
    pub fn heartbeat(&self, now: i64) -> Result<()> {
        self.connect()?.execute(
            "INSERT INTO service VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET seen=excluded.seen",
            [now],
        )?;
        Ok(())
    }
    pub fn request_monitor_stop(&self, stop: bool) -> Result<()> {
        self.connect()?.execute("INSERT INTO metadata VALUES('stop_monitor',?1) ON CONFLICT(name) DO UPDATE SET value=excluded.value",[if stop{"true"}else{"false"}])?;
        Ok(())
    }
    pub fn monitor_stop_requested(&self) -> Result<bool> {
        Ok(self.connect()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM metadata WHERE name='stop_monitor' AND value='true')",
            [],
            |r| r.get(0),
        )?)
    }
    pub fn snapshot(&self, now: i64) -> Result<Snapshot> {
        let mut conn = self.connect()?;
        let tx = conn.transaction()?;
        let policy = read_policy(&tx)?;
        let mut accounts = vec![];
        for account in read_accounts(&tx)? {
            let observation = read_observation(&tx, &account.id)?;
            let active: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM active WHERE account_id=?1)",
                [&account.id],
                |r| r.get(0),
            )?;
            let sessions = tx.query_row(
                "SELECT COUNT(*) FROM leases WHERE account_id=?1 AND expires>?2",
                params![account.id, now],
                |r| r.get(0),
            )?;
            accounts.push(AccountView {
                readiness: readiness(&account, observation.as_ref(), &policy, now),
                account,
                observation,
                active,
                sessions,
            });
        }
        let mut stmt = tx.prepare("SELECT body FROM events ORDER BY id DESC LIMIT 30")?;
        let events: Vec<Event> = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .map(|r| Ok(serde_json::from_str(&r?)?))
            .collect::<Result<_>>()?;
        let service_seen_at_ms = tx
            .query_row("SELECT seen FROM service WHERE id=1", [], |r| r.get(0))
            .optional()?
            .flatten();
        let handoffs = tx.prepare("SELECT substr(body,1,8193) FROM conversation_handoffs ORDER BY at_ms DESC,id DESC LIMIT 30")?
            .query_map([], |r| r.get::<_, String>(0))?
            .map(|r| Ok(serde_json::from_str(&r?)?))
            .collect::<Result<Vec<Handoff>>>()?;
        Ok(Snapshot {
            accounts,
            policy,
            events,
            handoffs,
            service_seen_at_ms,
            now_ms: now,
        })
    }
    /// A single IMMEDIATE transaction selects, audits and optionally reserves a launch.
    pub fn select(
        &self,
        provider: Provider,
        explicit: Option<&str>,
        reserve: bool,
        now: i64,
    ) -> Result<(Account, Option<String>)> {
        self.select_inner(provider, explicit, reserve, false, now, None)
    }
    pub fn preview(&self, provider: Provider, explicit: Option<&str>, now: i64) -> Result<Account> {
        Ok(self
            .select_inner(provider, explicit, false, true, now, None)?
            .0)
    }
    /// A reviewed preview cannot silently turn into a different reservation.
    pub fn reserve_preview(
        &self,
        provider: Provider,
        expected: &str,
        policy: &Policy,
        now: i64,
    ) -> Result<(Account, Option<String>)> {
        self.select_inner(
            provider,
            None,
            true,
            false,
            now,
            Some((Some(expected), policy)),
        )
    }
    pub fn select_client(
        &self,
        provider: Provider,
        explicit: Option<&str>,
        client: ClientKind,
        preview: bool,
        now: i64,
    ) -> Result<(Account, Option<String>)> {
        let policy = self.policy()?;
        ensure!(
            policy
                .client_rule(client, provider)
                .targets
                .contains(&provider),
            RouteUnavailable(
                "This client does not permit this native provider. Review its routing policy."
                    .into()
            )
        );
        self.select_inner(
            provider,
            explicit,
            !preview,
            preview,
            now,
            Some((None, &policy)),
        )
    }
    fn select_inner(
        &self,
        provider: Provider,
        explicit: Option<&str>,
        reserve: bool,
        preview: bool,
        now: i64,
        expected: Option<(Option<&str>, &Policy)>,
    ) -> Result<(Account, Option<String>)> {
        if !preview {
            self.require_live()?;
        }
        if let Some(id) = explicit {
            validate_id(id)?;
        }
        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let policy = read_policy(&tx)?;
        ensure!(
            expected.is_none_or(|(_, prior)| prior == &policy),
            RouteUnavailable("Routing policy changed. Review the route again.".into())
        );
        ensure!(
            policy.permits(provider),
            RouteUnavailable("Provider is excluded by routing policy.".into())
        );
        ensure!(
            !policy.paused || explicit.is_some(),
            RouteUnavailable(
                "Automatic routing is paused. Resume it or explicitly select an account.".into()
            )
        );
        tx.execute("DELETE FROM leases WHERE expires<=?1", [now])?;
        if reserve || preview {
            let count: usize = tx.query_row("SELECT COUNT(*) FROM leases", [], |r| r.get(0))?;
            ensure!(
                count < 20,
                RouteUnavailable(
                    "20 managed sessions are already running. Wait for one to finish.".into()
                )
            );
        }
        let current: Option<String> = tx
            .query_row(
                "SELECT account_id FROM active WHERE provider=?1",
                [provider.as_str()],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let mut candidates = vec![];
        for account in read_accounts(&tx)?
            .into_iter()
            .filter(|a| a.provider == provider)
        {
            let observation = read_observation(&tx, &account.id)?;
            let state = readiness(&account, observation.as_ref(), &policy, now);
            let allowed = state == Readiness::Ready
                || (explicit == Some(account.id.as_str())
                    && matches!(state, Readiness::Unknown | Readiness::Stale));
            if allowed && explicit.is_none_or(|id| id == account.id) {
                let pressure = observation.as_ref().map_or(100.0, Observation::pressure);
                let last: i64 = tx.query_row(
                    "SELECT last_launch FROM accounts WHERE id=?1",
                    [&account.id],
                    |r| r.get(0),
                )?;
                candidates.push((account, pressure, last));
            }
        }
        if candidates.is_empty() {
            bail!(RouteUnavailable(format!(
                "No eligible {provider} accounts. Refresh quotas, sign in, or wait for a reset. Unknown quota requires --account NAME; configured limits still apply."
            )));
        }
        let next_key = format!("next_{}", provider.as_str());
        let pending: Option<String> = tx
            .query_row(
                "SELECT value FROM metadata WHERE name=?1",
                [&next_key],
                |r| r.get(0),
            )
            .optional()?;
        let rp = RoutingProvider::from(provider);
        let eff_strategy = policy.effective_strategy(rp);
        let rotation = policy.provider_policies.get(&rp);
        candidates.sort_by(|a, b| {
            let rank_a = rotation
                .and_then(|r| r.rank_standalone(provider, &a.0.id))
                .unwrap_or(usize::MAX);
            let rank_b = rotation
                .and_then(|r| r.rank_standalone(provider, &b.0.id))
                .unwrap_or(usize::MAX);
            (Some(&b.0.id) == pending.as_ref())
                .cmp(&(Some(&a.0.id) == pending.as_ref()))
                .then_with(|| rank_a.cmp(&rank_b))
                .then_with(|| match eff_strategy {
                    Strategy::LeastUsed => a.1.total_cmp(&b.1).then(a.2.cmp(&b.2)),
                    Strategy::FillThenSwitch => (Some(&b.0.id) == current.as_ref())
                        .cmp(&(Some(&a.0.id) == current.as_ref()))
                        .then(b.1.total_cmp(&a.1)),
                    Strategy::RoundRobin => a.2.cmp(&b.2),
                })
                .then(a.0.id.cmp(&b.0.id))
        });
        let chosen = candidates.remove(0).0;
        ensure!(
            expected.is_none_or(|(id, _)| id.is_none_or(|id| id == chosen.id)),
            RouteUnavailable(
                "The proposed account changed. Review the route again before continuing.".into()
            )
        );
        if explicit.is_some() && !reserve && !preview {
            let o = read_observation(&tx, &chosen.id)?;
            ensure!(
                readiness(&chosen, o.as_ref(), &policy, now) == Readiness::Ready,
                "Selecting the next automatic account requires fresh quota. Use run --account for an explicit launch."
            );
            tx.execute("INSERT INTO metadata VALUES(?1,?2) ON CONFLICT(name) DO UPDATE SET value=excluded.value",params![next_key,chosen.id])?;
        }
        if reserve {
            tx.execute("DELETE FROM metadata WHERE name=?1", [&next_key])?;
        }
        if current.as_deref() != Some(&chosen.id) {
            tx.execute("INSERT INTO active VALUES(?1,?2) ON CONFLICT(provider) DO UPDATE SET account_id=excluded.account_id", params![provider.as_str(), chosen.id])?;
            let event = Event {
                at_ms: now,
                provider,
                from: current,
                to: Some(chosen.id.clone()),
                reason: if explicit.is_some() {
                    "Selected explicitly"
                } else {
                    "Selected below all configured limits"
                }
                .into(),
            };
            tx.execute(
                "INSERT INTO events(body) VALUES(?1)",
                [serde_json::to_string(&event)?],
            )?;
            tx.execute("DELETE FROM events WHERE id NOT IN (SELECT id FROM events ORDER BY id DESC LIMIT 1000)", [])?;
        }
        let lease = if reserve {
            // Monotonic ordering also works when concurrent launches share a millisecond.
            let stamp: i64 = tx.query_row(
                "SELECT MAX(COALESCE(MAX(last_launch),0)+1,?1) FROM accounts",
                [now],
                |r| r.get(0),
            )?;
            tx.execute(
                "UPDATE accounts SET last_launch=?1 WHERE id=?2",
                params![stamp, chosen.id],
            )?;
            let id = uuid::Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO leases VALUES(?1,?2,?3)",
                params![id, chosen.id, now + 15000],
            )?;
            Some(id)
        } else {
            None
        };
        if preview {
            tx.rollback()?;
        } else {
            tx.commit()?;
        }
        Ok((chosen, lease))
    }
    pub fn renew(&self, lease: &str, now: i64) -> Result<()> {
        ensure!(
            self.connect()?.execute(
                "UPDATE leases SET expires=?1 WHERE id=?2",
                params![now + 15000, lease]
            )? == 1,
            "Session reservation expired."
        );
        Ok(())
    }
    pub fn renew_or_restore(&self, lease: &str, account: &str, now: i64) -> Result<()> {
        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM leases WHERE id=?1)",
            [lease],
            |r| r.get(0),
        )?;
        if !exists {
            let count: usize =
                tx.query_row("SELECT COUNT(*) FROM leases WHERE expires>?1", [now], |r| {
                    r.get(0)
                })?;
            ensure!(
                count < 20,
                "Session accounting is full after wake. Existing process remains running."
            );
        }
        tx.execute("INSERT INTO leases VALUES(?1,?2,?3) ON CONFLICT(id) DO UPDATE SET expires=excluded.expires",params![lease,account,now+15000])?;
        tx.commit()?;
        Ok(())
    }
    pub fn release(&self, lease: &str) -> Result<()> {
        self.connect()?
            .execute("DELETE FROM leases WHERE id=?1", [lease])?;
        Ok(())
    }
    pub fn reconcile(&self, now: i64) -> Result<()> {
        let snapshot = self.snapshot(now)?;
        if snapshot.policy.paused {
            return Ok(());
        }
        for provider in Provider::ALL {
            if !snapshot.policy.permits(provider) {
                continue;
            }
            if snapshot.accounts.iter().any(|a| {
                a.account.provider == provider && a.active && a.readiness == Readiness::Ready
            }) {
                continue;
            }
            // No eligible replacement is a normal waiting state; never fabricate a recovery.
            if snapshot
                .accounts
                .iter()
                .any(|a| a.account.provider == provider && a.readiness == Readiness::Ready)
            {
                self.select(provider, None, false, now)?;
            }
        }
        Ok(())
    }
}
fn read_accounts(conn: &Connection) -> Result<Vec<Account>> {
    let mut stmt = conn.prepare(
        "SELECT id,provider,enabled,daily_limit,authenticated FROM accounts WHERE NOT EXISTS (SELECT 1 FROM removed_accounts WHERE key='private:'||accounts.provider||':'||accounts.id) ORDER BY provider,id",
    )?;
    stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, bool>(2)?,
            r.get::<_, Option<u64>>(3)?,
            r.get::<_, bool>(4)?,
        ))
    })?
    .map(|row| {
        let (id, provider, enabled, daily_token_limit, authenticated) = row?;
        Ok(Account {
            id,
            provider: provider.parse()?,
            enabled,
            daily_token_limit,
            authenticated,
        })
    })
    .collect()
}
const MAX_POLICY_BODY_BYTES: usize = 65_536;

fn read_policy(conn: &Connection) -> Result<Policy> {
    let raw: String = conn.query_row(
        "SELECT substr(body, 1, 65537) FROM settings WHERE id=1",
        [],
        |r| r.get(0),
    )?;
    ensure!(
        raw.len() <= MAX_POLICY_BODY_BYTES,
        "Stored routing policy exceeds the 64 KiB storage limit."
    );
    let p: Policy = serde_json::from_str(&raw)?;
    p.validate()?;
    Ok(p)
}
fn read_observation(conn: &Connection, id: &str) -> Result<Option<Observation>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT body FROM observations WHERE account_id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    raw.map(|r| Ok(serde_json::from_str(&r)?)).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_reports_soft_removed_collision_for_same_and_other_provider() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store
            .add(Provider::Claude, "tokenburner000", Some(500_000))
            .unwrap();
        let profile = store.root.join("profiles").join("tokenburner000");
        assert!(profile.is_dir());

        store
            .remove_account("private:claude:tokenburner000")
            .unwrap();
        assert!(store.accounts().unwrap().is_empty());

        for provider in [Provider::Claude, Provider::Codex] {
            let err = store
                .add(provider, "tokenburner000", None)
                .unwrap_err()
                .to_string();
            assert!(
                err.contains("Account 'tokenburner000' is in Removed accounts")
                    && err.contains("restore it"),
                "unexpected error for {provider}: {err}"
            );
        }
        // Soft-removed profile directory must remain intact for restoration.
        assert!(profile.is_dir());
    }

    #[test]
    fn add_cleans_up_newly_created_profile_dir_on_post_profile_failure_and_allows_retry() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let profile = store.root.join("profiles").join("tokenburner000");

        let err = store
            .add_with_post_profile(
                Provider::Antigravity,
                "tokenburner000",
                Some(250_000),
                |p| {
                    assert_eq!(p, profile);
                    assert!(p.is_dir());
                    bail!("simulated isolated keychain bootstrap failure");
                },
            )
            .unwrap_err()
            .to_string();
        assert!(err.contains("simulated isolated keychain bootstrap failure"));
        assert!(
            !profile.exists(),
            "newly created profile dir must be removed on failure"
        );
        assert!(store.accounts().unwrap().is_empty());

        // Immediate retry succeeds cleanly without hitting stale-folder collision.
        let added = store
            .add(Provider::Claude, "tokenburner000", Some(250_000))
            .unwrap();
        assert_eq!(added.id, "tokenburner000");
        assert!(profile.is_dir());
        assert_eq!(store.accounts().unwrap().len(), 1);
    }

    #[test]
    fn add_preserves_preexisting_profile_dir_on_collision() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let profile = store.root.join("profiles").join("existing");
        fs::create_dir_all(&profile).unwrap();
        let sentinel = profile.join("keep.txt");
        fs::write(&sentinel, b"do-not-delete").unwrap();

        let err = store
            .add(Provider::Claude, "existing", None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("already uses that name"));
        assert!(sentinel.is_file());
    }

    #[cfg(unix)]
    #[test]
    fn add_rejects_preexisting_symlink_without_deleting_it_or_target() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let target = dir.path().join("outside-target");
        fs::create_dir_all(&target).unwrap();
        let sentinel = target.join("keep.txt");
        fs::write(&sentinel, b"do-not-delete").unwrap();

        let profiles_dir = store.root.join("profiles");
        profiles::private_dir(&profiles_dir).unwrap();
        let sym = profiles_dir.join("sym-existing");
        std::os::unix::fs::symlink(&target, &sym).unwrap();

        let err = store
            .add(Provider::Claude, "sym-existing", None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("already uses that name"));
        assert!(fs::symlink_metadata(&sym).is_ok());
        assert!(sentinel.is_file());
    }

    #[test]
    fn demo_store_rejects_policy_enable_budget_auth_and_mutating_select_while_allowing_preview() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        crate::service::seed_demo(&store).unwrap();
        assert!(store.is_demo().unwrap());

        let now = crate::now_ms();
        // Read-only preview remains allowed on a demo store.
        let previewed = store
            .preview(Provider::Codex, Some("personal"), now)
            .unwrap();
        assert_eq!(previewed.id, "personal");

        // All mutating Store methods must fail closed on a demo store without altering state.
        let before_policy = store.policy().unwrap();
        let before_personal = store.account("personal").unwrap();

        let err_pol = store
            .update_policy(|p| {
                p.paused = !p.paused;
                Ok(())
            })
            .unwrap_err()
            .to_string();
        assert!(err_pol.contains("demonstration store"), "{err_pol}");

        let err_set_pol = store
            .set_policy(&Policy {
                paused: true,
                ..before_policy.clone()
            })
            .unwrap_err()
            .to_string();
        assert!(err_set_pol.contains("demonstration store"), "{err_set_pol}");

        let err_en = store
            .set_enabled("personal", false)
            .unwrap_err()
            .to_string();
        assert!(err_en.contains("demonstration store"), "{err_en}");

        let err_budget = store
            .set_budget("personal", 500_000)
            .unwrap_err()
            .to_string();
        assert!(err_budget.contains("demonstration store"), "{err_budget}");

        let err_auth = store
            .set_authenticated("personal", true)
            .unwrap_err()
            .to_string();
        assert!(err_auth.contains("demonstration store"), "{err_auth}");

        let err_sel = store
            .select(Provider::Codex, Some("work"), false, now)
            .unwrap_err()
            .to_string();
        assert!(err_sel.contains("demonstration store"), "{err_sel}");

        let err_client_sel = store
            .select_client(
                Provider::Codex,
                Some("work"),
                ClientKind::NativeCli,
                false,
                now,
            )
            .unwrap_err()
            .to_string();
        assert!(
            err_client_sel.contains("demonstration store"),
            "{err_client_sel}"
        );

        assert_eq!(store.policy().unwrap(), before_policy);
        let after_personal = store.account("personal").unwrap();
        assert_eq!(after_personal.enabled, before_personal.enabled);
        assert_eq!(
            after_personal.daily_token_limit,
            before_personal.daily_token_limit
        );
        assert_eq!(after_personal.authenticated, before_personal.authenticated);
    }
}
