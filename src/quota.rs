//! Trogdor-owned quota readers. Background monitoring uses in-process HTTPS only;
//! explicit manual checks may fall back to ephemeral, zero-inference isolated CLI probes
//! when Keychain ACLs block direct reads or inactive OAuth access tokens expire.
mod http;
mod isolated;
mod other;
pub use http::CredentialMetadata;

pub fn inspect_credential_metadata(
    provider: Provider,
    config: &Path,
    native: bool,
) -> Option<CredentialMetadata> {
    http::inspect_credential_metadata(provider, config, native)
}

pub fn has_readable_credentials(provider: Provider, config: &Path, native: bool) -> bool {
    inspect_credential_metadata(provider, config, native).is_some_and(|m| m.has_token)
}
use crate::{
    model::{Provider, QuotaWindow},
    profiles,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
static PROBES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
const MAX_BYTES: usize = 256 * 1024;
pub const SOURCE: &str = "Trogdor · direct quota API";
pub const SOURCE_CLI: &str = "Trogdor · isolated CLI quota probe";

pub fn is_trogdor_source(source: &str) -> bool {
    source == SOURCE || source == SOURCE_CLI
}

/// Inactive standby accounts are checked once per day so users can see overage readiness
/// without aggressive background polling. Stale daily readings still cannot authorize
/// automatic routing without a fresh check.
pub const INACTIVE_QUOTA_SECS: u64 = 86_400;

/// Serializable snapshot of a direct quota probe stored in SQLite so daily standby
/// cadences survive app restarts without fabricating fresh observation timestamps.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct PersistedQuota {
    pub root: PathBuf,
    pub checked_at_ms: i64,
    pub limits: Vec<crate::usage::Limit>,
    pub plan: Option<String>,
    pub confirmed: bool,
    pub error: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
}

/// Active accounts use the configured per-provider cadence; inactive standby accounts
/// fall back to the daily check cadence unless explicitly refreshed.
pub fn is_active_account(account: &crate::crew::Account, now: i64) -> bool {
    account.active
        || account.active_sessions > 0
        || (account.metrics.fresh(now)
            && account.metrics.velocity.is_finite()
            && account.metrics.velocity > 0.0)
}

pub fn interval_secs(
    account: &crate::crew::Account,
    settings: &crate::refresh::Settings,
    now: i64,
) -> u64 {
    let base = settings.get(&account.harness).quota_secs;
    if is_active_account(account, now) {
        base
    } else {
        base.max(INACTIVE_QUOTA_SECS)
    }
}
#[derive(Clone, Debug, Default)]
pub struct Probe {
    pub windows: Vec<QuotaWindow>,
    pub plan: Option<String>,
}
fn label(s: &str) -> Result<String> {
    ensure!(
        !s.is_empty() && s.len() <= 64 && !s.contains('@') && !s.chars().any(char::is_control),
        "Invalid quota label."
    );
    Ok(s.into())
}
fn reset(s: Option<&str>) -> Option<i64> {
    s.and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.timestamp_millis())
        .filter(|t| *t > 86_400_000)
}
fn push(
    windows: &mut Vec<QuotaWindow>,
    key: String,
    name: String,
    used: f64,
    reset: Option<i64>,
) -> Result<()> {
    ensure!(
        used.is_finite() && (0.0..=100.0).contains(&used),
        "Invalid quota percentage."
    );
    ensure!(
        windows.len() < 16 && name.len() <= 80 && !windows.iter().any(|w| w.key == key),
        "Invalid quota windows."
    );
    crate::model::validate_id(&key)?;
    windows.push(QuotaWindow {
        key,
        label: name,
        used_pct: used,
        resets_at_ms: reset,
    });
    Ok(())
}
pub fn parse_claude(value: &Value) -> Result<Probe> {
    ensure!(
        value["rate_limits_available"] == true,
        "Claude did not report quota."
    );
    let limits = &value["rate_limits"];
    let mut probe = Probe {
        plan: value["subscription_type"].as_str().map(label).transpose()?,
        ..Default::default()
    };
    for (field, key, name) in [
        ("five_hour", "five-hour", "5-hour · All models"),
        ("seven_day", "weekly", "Weekly · All models"),
        (
            "seven_day_oauth_apps",
            "weekly-oauth",
            "Weekly · OAuth apps",
        ),
        ("seven_day_opus", "weekly-opus", "Weekly · Opus"),
        ("seven_day_sonnet", "weekly-sonnet", "Weekly · Sonnet"),
    ] {
        if let Some(v) = limits.get(field).filter(|v| !v.is_null()) {
            push(
                &mut probe.windows,
                key.into(),
                name.into(),
                v["utilization"].as_f64().context("Invalid Claude quota.")?,
                reset(v["resets_at"].as_str()),
            )?;
        }
    }
    for (i, v) in limits["model_scoped"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let name = label(v["display_name"].as_str().context("Missing model name.")?)?;
        push(
            &mut probe.windows,
            format!("weekly-model-{i}"),
            format!("Weekly · {name}"),
            v["utilization"].as_f64().context("Invalid model quota.")?,
            reset(v["resets_at"].as_str()),
        )?;
    }
    ensure!(!probe.windows.is_empty(), "Claude did not report windows.");
    Ok(probe)
}
pub fn parse_antigravity(raw: &str) -> Result<Probe> {
    let mut windows = vec![];
    for line in raw.lines() {
        let parts: Vec<_> = line.trim().split('\t').collect();
        if parts.len() < 3 {
            continue;
        }
        let group = label(parts[0])?;
        let period = parts[1].to_ascii_lowercase();
        ensure!(
            period.contains("remaining") || period.contains("used"),
            "Unrecognized quota unit."
        );
        let name = parts[1]
            .strip_suffix(" Remaining")
            .or_else(|| parts[1].strip_suffix(" Used"))
            .unwrap_or(parts[1]);
        let key: String = format!("{group}-{name}")
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let percent: f64 = parts[2].trim().trim_end_matches('%').parse()?;
        let used = if period.contains("used") {
            percent
        } else {
            100. - percent
        };
        push(
            &mut windows,
            key,
            format!("{group} · {name}"),
            used,
            reset(parts.get(3).copied()),
        )?;
    }
    ensure!(!windows.is_empty(), "Antigravity did not report quota.");
    windows.sort_by_key(|w| {
        (
            !w.label.to_lowercase().contains("gemini"),
            !w.label.to_lowercase().contains("five hour"),
        )
    });
    Ok(Probe {
        windows,
        plan: None,
    })
}
fn sanitize_error(err: &anyhow::Error) -> String {
    let raw = format!("{err:#}");
    let mut flat = String::new();
    let mut prev_space = false;
    for ch in raw.chars() {
        let mapped = if ch.is_control() || ch.is_whitespace() {
            ' '
        } else {
            ch
        };
        if mapped == ' ' {
            if !prev_space && !flat.is_empty() {
                flat.push(' ');
                prev_space = true;
            }
        } else {
            flat.push(mapped);
            prev_space = false;
        }
        if flat.len() >= 240 {
            break;
        }
    }
    let trimmed = flat.trim();
    if trimmed.is_empty() {
        "Quota refresh failed.".into()
    } else {
        trimmed.to_string()
    }
}

async fn probe_with_fallback_checked(
    provider: Provider,
    config: &Path,
    expected_root: Option<&Path>,
    native: bool,
    allow_cli_fallback: bool,
) -> Result<(Probe, &'static str)> {
    let _permit = PROBES.acquire().await?;
    let concrete = config.canonicalize()?;
    if let Some(expected) = expected_root {
        ensure!(
            concrete == expected,
            "Account alias changed before quota read."
        );
    }
    match http::probe(provider, &concrete, native).await {
        Ok(result) => {
            ensure!(
                config.canonicalize()? == concrete,
                "Account alias changed during quota read."
            );
            Ok((result, SOURCE))
        }
        Err(_) if allow_cli_fallback => {
            let cli_res = isolated::probe(provider, &concrete, native).await;
            ensure!(
                config.canonicalize()? == concrete,
                "Account alias changed during quota read."
            );
            match cli_res {
                Ok(result) => Ok((result, SOURCE_CLI)),
                Err(cli_err) => Err(cli_err),
            }
        }
        Err(http_err) => {
            ensure!(
                config.canonicalize()? == concrete,
                "Account alias changed during quota read."
            );
            Err(http_err)
        }
    }
}

/// Read only the selected concrete account. Background monitoring (`allow_cli_fallback = false`)
/// uses strictly in-process HTTPS. Explicit manual single-account checks (`allow_cli_fallback = true`)
/// try in-process HTTPS first and fall back to an ephemeral, zero-inference isolated CLI probe when
/// Keychain ACLs block direct reads or short-lived OAuth access tokens on inactive accounts expire.
pub async fn probe_with_fallback(
    provider: Provider,
    config: &Path,
    native: bool,
    allow_cli_fallback: bool,
) -> Result<(Probe, &'static str)> {
    probe_with_fallback_checked(provider, config, None, native, allow_cli_fallback).await
}

/// Read only the selected concrete account in-process. No subprocess or login/refresh-token mutation.
pub async fn probe(provider: Provider, config: &Path, native: bool) -> Result<Probe> {
    probe_with_fallback(provider, config, native, false)
        .await
        .map(|(p, _)| p)
}
struct Cached {
    root: PathBuf,
    checked: Option<Instant>,
    checked_at_ms: i64,
    limits: Vec<crate::usage::Limit>,
    plan: Option<String>,
    confirmed: bool,
    error: Option<String>,
    source: &'static str,
}
impl Cached {
    fn update(
        root: PathBuf,
        prior: Option<Self>,
        result: Result<(Probe, &'static str)>,
        now: i64,
    ) -> Self {
        let prior = prior.filter(|old| old.root == root);
        let error = result.as_ref().err().map(sanitize_error);
        let (limits, plan, confirmed, source) = match result {
            Ok((probe, src)) => (
                probe
                    .windows
                    .into_iter()
                    .map(|w| crate::usage::Limit {
                        label: w.label,
                        used_pct: w.used_pct,
                        reset_at: w.resets_at_ms,
                        observed_at: now,
                        local_budget: false,
                        unconfirmed: false,
                    })
                    .collect(),
                probe.plan,
                true,
                src,
            ),
            Err(_) => {
                let (mut limits, plan, src) = prior
                    .map(|old| (old.limits, old.plan, old.source))
                    .unwrap_or_else(|| (Vec::new(), None, SOURCE));
                for l in &mut limits {
                    l.unconfirmed = true;
                }
                (limits, plan, false, src)
            }
        };
        Self {
            root,
            checked: Some(Instant::now()),
            checked_at_ms: now,
            limits,
            plan,
            confirmed,
            error,
            source,
        }
    }

    fn from_persisted(p: PersistedQuota) -> Option<Self> {
        if p.checked_at_ms <= 0
            || !p.root.is_absolute()
            || (p.confirmed && p.limits.is_empty())
            || p.limits.len() > 16
        {
            return None;
        }
        if let Some(plan) = &p.plan
            && label(plan).is_err()
        {
            return None;
        }
        if let Some(err) = &p.error
            && (err.len() > 512 || err.chars().any(char::is_control))
        {
            return None;
        }
        let source = match p.source.as_deref() {
            Some(s) if s == SOURCE_CLI => SOURCE_CLI,
            Some(s) if s == SOURCE => SOURCE,
            None => SOURCE,
            Some(_) => return None,
        };
        let limits_valid = p.limits.iter().all(|l| {
            !l.local_budget
                && (p.confirmed || l.unconfirmed)
                && l.used_pct.is_finite()
                && (0.0..=100.0).contains(&l.used_pct)
                && l.observed_at > 0
                && l.observed_at <= p.checked_at_ms
                && l.reset_at.is_none_or(|r| r > 0)
                && !l.label.is_empty()
                && l.label.len() <= 80
                && !l.label.chars().any(char::is_control)
        });
        if !limits_valid {
            return None;
        }
        Some(Self {
            root: p.root,
            checked: None,
            checked_at_ms: p.checked_at_ms,
            limits: p.limits,
            plan: p.plan,
            confirmed: p.confirmed,
            error: p.error,
            source,
        })
    }

    fn to_persisted(&self) -> PersistedQuota {
        PersistedQuota {
            root: self.root.clone(),
            checked_at_ms: self.checked_at_ms,
            limits: self.limits.clone(),
            plan: self.plan.clone(),
            confirmed: self.confirmed,
            error: self.error.clone(),
            source: Some(self.source.into()),
        }
    }

    fn within_interval(&self, interval_secs: u64, now: i64) -> bool {
        if let Some(checked) = self.checked {
            checked.elapsed() < Duration::from_secs(interval_secs)
        } else {
            let interval_ms = i64::try_from(interval_secs)
                .unwrap_or(i64::MAX)
                .saturating_mul(1_000);
            self.checked_at_ms > 0
                && self.checked_at_ms <= now
                && now.saturating_sub(self.checked_at_ms) < interval_ms
        }
    }
}
fn is_strict_descendant(path: &Path, container: &Path) -> bool {
    path != container && path.starts_with(container)
}

fn allowed_root(
    home_canon: &Path,
    store_profiles_canon: Option<&Path>,
    harness: &str,
    canonical_root: &Path,
) -> bool {
    let relative = match harness {
        "codex" => ".codex",
        "claude" => ".claude",
        "antigravity" => ".gemini/antigravity-cli",
        "gemini" => ".gemini",
        "grok" => ".grok",
        "copilot" => ".copilot",
        _ => return false,
    };
    let crew_homes = home_canon.join(".crew-homes");
    canonical_root == home_canon.join(relative)
        || is_strict_descendant(canonical_root, &crew_homes)
        || store_profiles_canon.is_some_and(|p| is_strict_descendant(canonical_root, p))
        || canonical_root.parent() == Some(home_canon)
            && canonical_root
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with(&format!(".{harness}-")))
}

fn cache_key(is_private: bool, account_key: &str) -> String {
    if is_private {
        format!("private:{account_key}")
    } else {
        account_key.to_string()
    }
}
#[derive(Clone, Copy, Default)]
pub struct RefreshOptions<'a> {
    pub store_root: Option<&'a Path>,
    pub force: bool,
    pub allow_cli_fallback: bool,
    pub only_key: Option<&'a str>,
}

#[derive(Default)]
pub struct Collector {
    cache: BTreeMap<String, Cached>,
}
impl Collector {
    /// Restore previously persisted direct-quota observations (preserving original timestamps).
    pub fn load_persisted(&mut self, entries: BTreeMap<String, PersistedQuota>) {
        let max_ts = crate::now_ms().saturating_add(5_000);
        for (key, entry) in entries.into_iter().take(200) {
            if entry.checked_at_ms > max_ts {
                continue;
            }
            if let Some(cached) = Cached::from_persisted(entry) {
                self.cache.entry(key).or_insert(cached);
            }
        }
    }

    /// Snapshot cached direct-quota readings for SQLite persistence across restarts.
    pub fn export_persisted(&self) -> BTreeMap<String, PersistedQuota> {
        self.cache
            .iter()
            .take(200)
            .map(|(k, v)| (k.clone(), v.to_persisted()))
            .collect()
    }

    /// At most four native probes at once; failed reads never renew a prior limit's timestamp.
    pub async fn refresh(&mut self, snapshot: &mut crate::crew::Snapshot, home: &Path) {
        self.refresh_scheduled(snapshot, home, &Default::default(), false)
            .await;
    }
    pub async fn refresh_scheduled(
        &mut self,
        snapshot: &mut crate::crew::Snapshot,
        home: &Path,
        settings: &crate::refresh::Settings,
        force: bool,
    ) -> bool {
        self.refresh_scheduled_for(snapshot, home, settings, force, None)
            .await
    }
    /// Returns `true` iff the internal cache changed (a probe finished or an obsolete key was evicted).
    pub async fn refresh_scheduled_for(
        &mut self,
        snapshot: &mut crate::crew::Snapshot,
        home: &Path,
        settings: &crate::refresh::Settings,
        force: bool,
        only_key: Option<&str>,
    ) -> bool {
        self.refresh_with_options(
            snapshot,
            home,
            settings,
            RefreshOptions {
                force,
                only_key,
                ..Default::default()
            },
        )
        .await
    }

    pub async fn refresh_with_options(
        &mut self,
        snapshot: &mut crate::crew::Snapshot,
        home: &Path,
        settings: &crate::refresh::Settings,
        opts: RefreshOptions<'_>,
    ) -> bool {
        let now = crate::now_ms();
        let home_canon = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
        let is_private = opts.store_root.is_some();
        let store_profiles_canon = opts
            .store_root
            .map(|r| r.join("profiles"))
            .and_then(|p| p.canonicalize().ok());
        // CLI subprocess fallback is strictly limited to explicit single-account checks.
        let cli_fallback = opts.allow_cli_fallback && opts.only_key.is_some();
        let mut jobs = tokio::task::JoinSet::new();
        for account in snapshot.accounts.iter().take(200) {
            if let Some(target) = opts.only_key
                && account.key != target
            {
                continue;
            }
            let harness = account.harness.as_str();
            let Ok(root) = account.root.canonicalize() else {
                continue;
            };
            if !allowed_root(&home_canon, store_profiles_canon.as_deref(), harness, &root) {
                continue;
            }
            let ckey = cache_key(is_private, &account.key);
            let base_interval = settings.get(harness).quota_secs;
            let interval = interval_secs(account, settings, now);
            if self.cache.get(&ckey).is_some_and(|cached| {
                // Failed probes use the base retry interval instead of blocking for 24h.
                let effective = if cached.confirmed {
                    interval
                } else {
                    base_interval
                };
                !opts.force && cached.root == root && cached.within_interval(effective, now)
            }) {
                continue;
            }
            let native =
                !is_private && (account.id == "local" || account.id == format!("{harness}-local"));
            let requested = account.root.clone();
            let harness = harness.to_string();
            jobs.spawn(async move {
                let result = if let Ok(provider) = harness.parse::<Provider>() {
                    probe_with_fallback_checked(
                        provider,
                        &requested,
                        Some(&root),
                        native,
                        cli_fallback,
                    )
                    .await
                } else {
                    let res = other::probe(&harness, &root).await.map(|p| (p, SOURCE));
                    if requested.canonicalize().ok().as_deref() != Some(root.as_path()) {
                        Err(anyhow::anyhow!("Account alias changed during quota read."))
                    } else {
                        res
                    }
                };
                (ckey, root, result)
            });
        }
        let mut dirty = false;
        while let Some(Ok((ckey, root, result))) = jobs.join_next().await {
            let prior = self.cache.remove(&ckey);
            self.cache
                .insert(ckey, Cached::update(root, prior, result, now));
            dirty = true;
        }

        if opts.only_key.is_none() {
            let before = self.cache.len();
            self.cache.retain(|key, _| {
                if key.starts_with("private:") != is_private {
                    return true;
                }
                snapshot
                    .accounts
                    .iter()
                    .any(|a| cache_key(is_private, &a.key) == *key)
            });
            if self.cache.len() != before {
                dirty = true;
            }
        }
        for a in &mut snapshot.accounts {
            let ckey = cache_key(is_private, &a.key);
            if let Some(cached) = self.cache.get(&ckey).filter(|c| {
                a.root.canonicalize().is_ok_and(|root| {
                    root == c.root
                        && allowed_root(
                            &home_canon,
                            store_profiles_canon.as_deref(),
                            &a.harness,
                            &root,
                        )
                })
            }) {
                if let Some(error) = &cached.error {
                    let note = format!("{} direct quota: {error}", a.harness);
                    if snapshot.notices.len() < 32 && !snapshot.notices.contains(&note) {
                        snapshot.notices.push(note);
                    }
                }
                // A failed direct read must not erase separately observed Crew/native limits.
                // Their original timestamps and source remain authoritative.
                if !cached.confirmed && !is_trogdor_source(&a.vendor_source) && !a.limits.is_empty()
                {
                    continue;
                }
                a.limits = cached.limits.clone();
                a.plan_type = cached.plan.clone();
                a.vendor_source = cached.source.into();
                a.quota_status = if cached.confirmed && !cached.limits.is_empty() {
                    if cached.limits.iter().all(|l| l.fresh(now)) {
                        "fresh".into()
                    } else if !is_active_account(a, now) {
                        "standby_daily".into()
                    } else {
                        "stale".into()
                    }
                } else if cached.confirmed {
                    "unavailable".into()
                } else {
                    format!(
                        "{} · {}",
                        if cached.limits.is_empty() {
                            "unavailable"
                        } else {
                            "stale"
                        },
                        cached.error.as_deref().unwrap_or("Refresh failed")
                    )
                };
            }
        }
        dirty
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn configured_quota_interval_keeps_cached_age_without_starting_a_probe() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().canonicalize().unwrap();
        let root = home.join(".codex");
        std::fs::create_dir(&root).unwrap();
        let at = crate::now_ms() - 65_000;
        let mut cached = Cached::update(
            root.clone(),
            None,
            Ok((
                Probe {
                    windows: vec![QuotaWindow {
                        key: "weekly".into(),
                        label: "Weekly".into(),
                        used_pct: 34.,
                        resets_at_ms: None,
                    }],
                    plan: None,
                },
                SOURCE,
            )),
            at,
        );
        cached.checked = Some(Instant::now() - Duration::from_secs(65));
        let checked = cached.checked;
        let mut collector = Collector::default();
        collector.cache.insert("codex:fixture".into(), cached);
        let mut snapshot = crate::crew::Snapshot {
            accounts: vec![crate::crew::Account {
                key: "codex:fixture".into(),
                id: "fixture".into(),
                harness: "codex".into(),
                active: true,
                root,
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut settings = crate::refresh::Settings::default();
        settings.0.insert(
            "codex".into(),
            crate::refresh::Rate {
                usage_secs: 1,
                quota_secs: 600,
            },
        );
        collector
            .refresh_scheduled(&mut snapshot, &home, &settings, false)
            .await;
        assert_eq!(collector.cache["codex:fixture"].checked, checked);
        assert_eq!(snapshot.accounts[0].limits[0].observed_at, at);
        assert_eq!(snapshot.accounts[0].limits[0].used_pct, 34.);
        assert!(!snapshot.accounts[0].limits[0].fresh(at + 120_001));
    }
    #[tokio::test]
    async fn failed_direct_read_retains_independent_observation_without_freshening_it() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().canonicalize().unwrap();
        let root = home.join(".codex");
        std::fs::create_dir(&root).unwrap();
        let at = crate::now_ms() - 130_000;
        let probe = parse_antigravity("Gemini Models\tWeekly Limit Remaining\t30%").unwrap();
        let old = Cached::update(root.clone(), None, Ok((probe, SOURCE)), at - 30_000);
        let failed = Cached::update(
            root.clone(),
            Some(old),
            Err(anyhow::anyhow!("Locked credential")),
            at,
        );
        let observed = crate::usage::Limit {
            label: "Weekly".into(),
            used_pct: 34.,
            reset_at: None,
            observed_at: at,
            local_budget: false,
            unconfirmed: false,
        };
        let mut snapshot = crate::crew::Snapshot {
            accounts: vec![crate::crew::Account {
                key: "codex:fixture".into(),
                id: "fixture".into(),
                harness: "codex".into(),
                root,
                limits: vec![observed],
                vendor_source: "Crew live collector".into(),
                quota_status: "fresh".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut collector = Collector::default();
        collector.cache.insert("codex:fixture".into(), failed);
        collector.refresh(&mut snapshot, &home).await;
        let account = &snapshot.accounts[0];
        assert_eq!(account.vendor_source, "Crew live collector");
        assert_eq!(account.limits[0].used_pct, 34.);
        assert_eq!(account.limits[0].observed_at, at);
        assert!(!account.limits[0].fresh(crate::now_ms()));
        assert!(snapshot.notices[0].contains("Locked credential"));
    }
    #[test]
    fn quota_parsers_preserve_binding_windows_and_reject_unsafe_capacity() {
        let claude=parse_claude(&json!({"rate_limits_available":true,"rate_limits":{"five_hour":null,"seven_day":{"utilization":36,"resets_at":null},"model_scoped":[{"display_name":"Fable","utilization":0}]}})).unwrap();
        assert_eq!(claude.windows.len(), 2);
        assert_eq!(claude.windows[0].used_pct, 36.);
        assert!(claude.windows[0].resets_at_ms.is_none());
        let agy=parse_antigravity("Gemini Models\tFive Hour Limit Remaining\t98%\t2026-12-01T00:00:00Z\nGemini Models\tWeekly Limit Remaining\t0%\t2026-12-04T00:00:00Z\nClaude & GPT Models\tWeekly Limit Remaining\t100%\t1970-01-01T00:00:00Z").unwrap();
        assert_eq!(agy.windows.len(), 3);
        assert_eq!(agy.windows[0].used_pct, 2.);
        assert_eq!(agy.windows[1].used_pct, 100.);
        assert_eq!(agy.windows[2].resets_at_ms, None);
        for pct in ["NaN", "101", "-1"] {
            assert!(
                parse_antigravity(&format!("Gemini Models\tWeekly Limit Remaining\t{pct}%"))
                    .is_err()
            );
        }
        assert!(parse_antigravity("Gemini\tprice\t25%").is_err());
        assert!(parse_claude(&json!({"rate_limits_available":true,"rate_limits":{"seven_day":{"utilization":101}}})).is_err());
        let gemini = other::parse_gemini(
            &json!({"buckets":[{"modelId":"gemini-pro","remainingFraction":0.3}]}),
        )
        .unwrap();
        assert_eq!(gemini.windows[0].used_pct, 70.);
        assert!(
            other::parse_gemini(&json!({"buckets":[{"modelId":"bad","remainingFraction":2}]}))
                .is_err()
        );
        assert_eq!(
            other::parse_copilot(
                &json!({"quotaSnapshots":{"premium_interactions":{"remainingPercentage":75}}})
            )
            .unwrap()
            .windows[0]
                .used_pct,
            25.
        );
        let grok =
            other::parse_grok(&json!({"creditUsagePercent":40,"subscription_tier":"Pro"})).unwrap();
        assert_eq!(grok.windows[0].used_pct, 40.);
        assert_eq!(grok.plan.as_deref(), Some("Pro"));
    }
    #[test]
    fn failed_probe_keeps_original_age_and_alias_change_discards_old_account_quota() {
        let initial = parse_antigravity("Gemini Models\tWeekly Limit Remaining\t30%").unwrap();
        let first = Cached::update(PathBuf::from("one"), None, Ok((initial, SOURCE)), 1000);
        let failed = Cached::update(
            PathBuf::from("one"),
            Some(first),
            Err(anyhow::anyhow!("failed")),
            2000,
        );
        assert!(!failed.confirmed);
        assert_eq!(failed.limits[0].observed_at, 1000);
        assert!(!failed.limits[0].fresh(2000));
        let switched = Cached::update(
            PathBuf::from("two"),
            Some(failed),
            Err(anyhow::anyhow!("failed")),
            3000,
        );
        assert!(switched.limits.is_empty());
    }

    #[tokio::test]
    async fn inactive_account_uses_daily_standby_cadence_and_persists_across_restarts() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().canonicalize().unwrap();
        let root = home.join(".codex-standby");
        std::fs::create_dir(&root).unwrap();
        let store = crate::store::Store::open(d.path().join("store")).unwrap();
        let now = crate::now_ms();
        let four_hours_ago = now - 4 * 3_600 * 1_000;

        let mut first = Collector::default();
        first.cache.insert(
            "codex:standby".into(),
            Cached {
                root: root.clone(),
                checked: None,
                checked_at_ms: four_hours_ago,
                limits: vec![crate::usage::Limit {
                    label: "Weekly".into(),
                    used_pct: 22.0,
                    reset_at: Some(now + 86_400_000),
                    observed_at: four_hours_ago,
                    local_budget: false,
                    unconfirmed: false,
                }],
                plan: Some("Plus".into()),
                confirmed: true,
                error: None,
                source: SOURCE,
            },
        );
        store.save_quota_cache(&first.export_persisted()).unwrap();

        // Simulate app restart: load persisted daily check into a fresh Collector.
        let mut restarted = Collector::default();
        restarted.load_persisted(store.load_quota_cache().unwrap());

        let mut snapshot = crate::crew::Snapshot {
            accounts: vec![crate::crew::Account {
                key: "codex:standby".into(),
                id: "standby".into(),
                harness: "codex".into(),
                active: false,
                active_sessions: 0,
                root: root.clone(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let settings = crate::refresh::Settings::default(); // 45s for active accounts
        assert_eq!(
            interval_secs(&snapshot.accounts[0], &settings, now),
            INACTIVE_QUOTA_SECS
        );

        // Inactive account was checked 4h ago -> must NOT re-probe yet, must return dirty=false
        // (zero idle SQLite writes), must surface standby_daily, and must NEVER mark a 4h-old limit fresh.
        let dirty = restarted
            .refresh_scheduled(&mut snapshot, &home, &settings, false)
            .await;
        assert!(!dirty);
        let a = &snapshot.accounts[0];
        assert_eq!(a.quota_status, "standby_daily");
        assert_eq!(a.limits.len(), 1);
        assert_eq!(a.limits[0].used_pct, 22.0);
        assert_eq!(a.limits[0].observed_at, four_hours_ago);
        assert!(!a.limits[0].fresh(now));

        // Activating the account switches it back to the fast configured interval immediately.
        snapshot.accounts[0].active = true;
        assert_eq!(
            interval_secs(&snapshot.accounts[0], &settings, now),
            settings.get("codex").quota_secs
        );
    }

    #[test]
    fn persisted_quota_rejects_poisoned_fields_and_future_timestamps() {
        let now = crate::now_ms();
        let abs = std::env::temp_dir().join("trogdor-quota-test");
        let valid_limit = |observed_at: i64| crate::usage::Limit {
            label: "Weekly".into(),
            used_pct: 25.0,
            reset_at: Some(now + 86_400_000),
            observed_at,
            local_budget: false,
            unconfirmed: false,
        };
        // Reject out-of-range percentage
        let mut bad_pct = valid_limit(now - 10_000);
        bad_pct.used_pct = 105.0;
        assert!(
            Cached::from_persisted(PersistedQuota {
                root: abs.clone(),
                checked_at_ms: now - 10_000,
                limits: vec![bad_pct],
                plan: None,
                confirmed: true,
                error: None,
                source: None,
            })
            .is_none()
        );
        // Reject time-bomb observed_at > checked_at_ms
        assert!(
            Cached::from_persisted(PersistedQuota {
                root: abs.clone(),
                checked_at_ms: now - 10_000,
                limits: vec![valid_limit(now + 30_000)],
                plan: None,
                confirmed: true,
                error: None,
                source: None,
            })
            .is_none()
        );
        // Reject confirmed with empty limits
        assert!(
            Cached::from_persisted(PersistedQuota {
                root: abs.clone(),
                checked_at_ms: now - 10_000,
                limits: vec![],
                plan: None,
                confirmed: true,
                error: None,
                source: None,
            })
            .is_none()
        );
        // Reject local_budget=true and control chars in label
        let mut local_l = valid_limit(now - 10_000);
        local_l.local_budget = true;
        assert!(
            Cached::from_persisted(PersistedQuota {
                root: abs.clone(),
                checked_at_ms: now - 10_000,
                limits: vec![local_l],
                plan: None,
                confirmed: true,
                error: None,
                source: None,
            })
            .is_none()
        );
        // Reject relative path
        assert!(
            Cached::from_persisted(PersistedQuota {
                root: PathBuf::from("relative/path"),
                checked_at_ms: now - 10_000,
                limits: vec![valid_limit(now - 10_000)],
                plan: None,
                confirmed: true,
                error: None,
                source: None,
            })
            .is_none()
        );
        // load_persisted rejects future checked_at_ms
        let mut collector = Collector::default();
        let mut entries = BTreeMap::new();
        entries.insert(
            "codex:future".into(),
            PersistedQuota {
                root: abs.clone(),
                checked_at_ms: now + 60_000,
                limits: vec![valid_limit(now + 60_000)],
                plan: None,
                confirmed: true,
                error: None,
                source: None,
            },
        );
        collector.load_persisted(entries);
        assert!(collector.export_persisted().is_empty());

        // Reject unconfirmed cache row claiming confirmed limits
        assert!(
            Cached::from_persisted(PersistedQuota {
                root: abs.clone(),
                checked_at_ms: now - 10_000,
                limits: vec![valid_limit(now - 10_000)],
                plan: None,
                confirmed: false,
                error: Some("failed".into()),
                source: Some(SOURCE.into()),
            })
            .is_none()
        );

        // Cached::update sanitizes multiline/oversized errors so persistence always survives restart.
        let noisy_err = anyhow::anyhow!(format!("line1\n\t{}\x07", "x".repeat(600)));
        let updated = Cached::update(abs, None, Err(noisy_err), now - 5_000);
        let persisted = updated.to_persisted();
        assert!(persisted.error.as_deref().unwrap().len() <= 240);
        assert!(
            !persisted
                .error
                .as_deref()
                .unwrap()
                .chars()
                .any(char::is_control)
        );
        assert!(Cached::from_persisted(persisted).is_some());
    }

    #[tokio::test]
    async fn crew_and_private_cache_namespaces_never_evict_or_collide() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().join("home");
        let store_root = d.path().join("store");
        let crew_root = home.join(".codex-work");
        let priv_root = store_root.join("profiles/work/.codex");
        std::fs::create_dir_all(&crew_root).unwrap();
        std::fs::create_dir_all(&priv_root).unwrap();
        let crew_root = crew_root.canonicalize().unwrap();
        let priv_root = priv_root.canonicalize().unwrap();
        let now = crate::now_ms();

        let make_cached = |root: PathBuf, used_pct: f64, source: &'static str| Cached {
            root,
            checked: Some(Instant::now()),
            checked_at_ms: now - 1_000,
            limits: vec![crate::usage::Limit {
                label: "Weekly".into(),
                used_pct,
                reset_at: Some(now + 86_400_000),
                observed_at: now - 1_000,
                local_budget: false,
                unconfirmed: false,
            }],
            plan: Some("Plus".into()),
            confirmed: true,
            error: None,
            source,
        };

        let mut collector = Collector::default();
        collector.cache.insert(
            "codex:work".into(),
            make_cached(crew_root.clone(), 12.0, SOURCE),
        );
        collector.cache.insert(
            "private:codex:work".into(),
            make_cached(priv_root.clone(), 88.0, SOURCE_CLI),
        );
        collector.cache.insert(
            "private:claude:standby".into(),
            make_cached(priv_root.clone(), 45.0, SOURCE_CLI),
        );

        let settings = crate::refresh::Settings::default();
        // A Crew background poll must NOT evict private entries or collide on `codex:work`.
        let mut crew_snap = crate::crew::Snapshot {
            accounts: vec![crate::crew::Account {
                key: "codex:work".into(),
                id: "work".into(),
                harness: "codex".into(),
                active: true,
                root: crew_root,
                ..Default::default()
            }],
            ..Default::default()
        };
        let dirty = collector
            .refresh_with_options(&mut crew_snap, &home, &settings, RefreshOptions::default())
            .await;
        assert!(!dirty);
        assert_eq!(crew_snap.accounts[0].limits[0].used_pct, 12.0);
        assert_eq!(crew_snap.accounts[0].vendor_source, SOURCE);
        assert!(collector.cache.contains_key("private:codex:work"));
        assert!(collector.cache.contains_key("private:claude:standby"));

        // Private snapshot reads its own namespaced entry without touching Crew.
        let mut priv_snap = crate::crew::Snapshot {
            accounts: vec![crate::crew::Account {
                key: "codex:work".into(),
                id: "work".into(),
                harness: "codex".into(),
                active: true,
                root: priv_root,
                ..Default::default()
            }],
            ..Default::default()
        };
        let _ = collector
            .refresh_with_options(
                &mut priv_snap,
                &home,
                &settings,
                RefreshOptions {
                    store_root: Some(&store_root),
                    only_key: Some("codex:work"),
                    ..Default::default()
                },
            )
            .await;
        assert_eq!(priv_snap.accounts[0].limits[0].used_pct, 88.0);
        assert_eq!(priv_snap.accounts[0].vendor_source, SOURCE_CLI);
        assert!(collector.cache.contains_key("codex:work"));
    }

    #[tokio::test]
    async fn probe_with_fallback_disabled_stays_strictly_in_process() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&root).unwrap();
        let err = probe_with_fallback(Provider::Antigravity, &root, false, false)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("no readable sign-in"), "{err}");

        // Gemini proto3 zero-omission accepts valid resetTime and rejects invalid resetTime.
        let exhausted = other::parse_gemini(
            &json!({"buckets":[{"modelId":"gemini-pro","resetTime":"2026-12-05T00:00:00Z"}]}),
        )
        .unwrap();
        assert_eq!(exhausted.windows[0].used_pct, 100.0);
        assert!(
            other::parse_gemini(
                &json!({"buckets":[{"modelId":"gemini-pro","resetTime":"garbage"}]})
            )
            .is_err()
        );
    }
}
