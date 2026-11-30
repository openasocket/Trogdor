//! Trogdor-owned quota readers. Background and manual checks run fast in-process HTTPS first
//! (`PROBES(4)`), and when `allow_cli_fallback` is enabled, typed Keychain-locked or HTTP 401/403
//! failures run a bounded Phase-2 isolated zero-inference CLI fallback (`CLI_PROBES(2)`) with a
//! 15-minute non-forced retry backoff.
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
static CLI_PROBES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
const MAX_BYTES: usize = 256 * 1024;
pub const SOURCE: &str = "Trogdor · direct quota API";
pub const SOURCE_ANTIGRAVITY: &str = "Trogdor · Antigravity quota API";
pub const SOURCE_CLI: &str = "Trogdor · isolated CLI quota probe";

pub fn is_trogdor_source(source: &str) -> bool {
    source == SOURCE || source == SOURCE_CLI || source == SOURCE_ANTIGRAVITY
}

/// Inactive standby accounts default to a once-per-day check cadence so users can see
/// overage readiness without aggressive background polling. Standby readings still cannot
/// authorize automatic routing without a fresh check.
pub const INACTIVE_QUOTA_SECS: u64 = crate::model::DEFAULT_STANDBY_QUOTA_SECS;

/// Minimum cooldown between automatic (non-forced) CLI fallback retries for an account whose
/// prior CLI fallback failed, preventing 45s retry storms on Keychain-locked profiles.
pub const CLI_RETRY_BACKOFF_SECS: u64 = 900;

/// Single banked quota-reset credit (e.g., Codex `/backend-api/wham/rate-limit-reset-credits`).
/// Strictly read-only observational metadata; Trogdor never redeems reset credits automatically.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResetCreditItem {
    pub title: String,
    pub status: String,
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
}

/// Server-reported banked quota reset credits for an account (currently Codex).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResetCredits {
    pub available_count: u32,
    #[serde(default)]
    pub items: Vec<ResetCreditItem>,
}

/// Server-reported Claude extra-usage overage pool (parsed from `/api/oauth/usage` with zero extra calls).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ExtraUsage {
    pub is_enabled: bool,
    #[serde(default)]
    pub used_credits: Option<f64>,
    #[serde(default)]
    pub monthly_limit: Option<f64>,
    #[serde(default)]
    pub utilization_pct: Option<f64>,
}

pub(super) fn is_unsafe_quota_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}'
        )
}

pub(super) fn normalize_zero(v: f64) -> f64 {
    if v == 0.0 { 0.0 } else { v }
}

pub fn valid_reset_credits(rc: &ResetCredits) -> bool {
    rc.available_count <= 1_000
        && rc.items.len() <= 16
        && rc.items.iter().all(|item| {
            !item.title.is_empty()
                && item.title.len() <= 80
                && !item.title.chars().any(is_unsafe_quota_char)
                && !item.status.is_empty()
                && item.status.len() <= 32
                && !item.status.chars().any(is_unsafe_quota_char)
                && item
                    .expires_at_ms
                    .is_none_or(|t| t > 86_400_000 && t <= MAX_REASONABLE_TIMESTAMP_MS)
        })
}

pub fn valid_extra_usage(eu: &ExtraUsage) -> bool {
    eu.used_credits
        .is_none_or(|v| v.is_finite() && (0.0..=1_000_000_000.0).contains(&v))
        && eu
            .monthly_limit
            .is_none_or(|v| v.is_finite() && (0.0..=1_000_000_000.0).contains(&v))
        && eu
            .utilization_pct
            .is_none_or(|v| v.is_finite() && (0.0..=100.0).contains(&v))
}

/// Serializable snapshot of a direct quota probe stored in SQLite so standby cadences
/// survive app restarts without fabricating fresh observation timestamps.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct PersistedQuota {
    pub root: PathBuf,
    pub checked_at_ms: i64,
    pub limits: Vec<crate::usage::Limit>,
    pub plan: Option<String>,
    pub confirmed: bool,
    pub error: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub cli_attempted_at_ms: i64,
    #[serde(default)]
    pub reset_credits: Option<ResetCredits>,
    #[serde(default)]
    pub extra_usage: Option<ExtraUsage>,
}

/// Active accounts use the configured per-provider cadence; inactive standby accounts
/// fall back to the configured standby check cadence unless explicitly refreshed.
pub fn is_active_account(account: &crate::crew::Account, now: i64) -> bool {
    account.active
        || account.active_sessions > 0
        || (account.metrics.fresh(now)
            && account.metrics.velocity.is_finite()
            && account.metrics.velocity > 0.0)
}

pub fn is_system_default_account(
    account: &crate::crew::Account,
    is_private: bool,
    defaults: Option<&crate::shim::ActiveDefaults>,
) -> bool {
    let Some(defaults) = defaults else {
        return false;
    };
    let Some(tool) = crate::shim::ShimTool::parse(&account.harness) else {
        return false;
    };
    let Some(entry) = defaults.get(tool) else {
        return false;
    };
    if entry.config_root == account.root {
        return true;
    }
    let expected_prefix = if is_private { "private:" } else { "crew:" };
    if entry.account_key.strip_prefix(expected_prefix) == Some(account.key.as_str()) {
        return true;
    }
    match (
        entry.config_root.canonicalize(),
        account.root.canonicalize(),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

pub fn interval_secs_with_standby(
    account: &crate::crew::Account,
    settings: &crate::refresh::Settings,
    standby_quota_secs: u64,
    now: i64,
) -> u64 {
    let base = settings.get(&account.harness).quota_secs;
    if is_active_account(account, now) {
        base
    } else {
        let standby = standby_quota_secs.clamp(
            crate::model::MIN_STANDBY_QUOTA_SECS,
            crate::model::MAX_STANDBY_QUOTA_SECS,
        );
        base.max(standby)
    }
}

pub fn interval_secs(
    account: &crate::crew::Account,
    settings: &crate::refresh::Settings,
    now: i64,
) -> u64 {
    interval_secs_with_standby(account, settings, INACTIVE_QUOTA_SECS, now)
}

/// True when any confirmed provider window reports a reset timestamp at or before `now`.
pub fn has_elapsed_reset(limits: &[crate::usage::Limit], now: i64) -> bool {
    limits
        .iter()
        .any(|l| !l.local_budget && !l.unconfirmed && l.reset_at.is_some_and(|r| r <= now))
}
#[derive(Clone, Debug, Default)]
pub struct Probe {
    pub windows: Vec<QuotaWindow>,
    pub plan: Option<String>,
    pub reset_credits: Option<ResetCredits>,
    pub extra_usage: Option<ExtraUsage>,
}
fn label(s: &str) -> Result<String> {
    ensure!(
        !s.is_empty() && s.len() <= 64 && !s.contains('@') && !s.chars().any(char::is_control),
        "Invalid quota label."
    );
    Ok(s.into())
}
const MAX_REASONABLE_TIMESTAMP_MS: i64 = 32_503_680_000_000; // year 3000 UTC

pub(super) fn parse_timestamp_ms(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => {
            let raw = n.as_i64().or_else(|| {
                let f = n.as_f64()?;
                (f.is_finite() && f >= 0.0 && f <= MAX_REASONABLE_TIMESTAMP_MS as f64)
                    .then_some(f as i64)
            })?;
            let ms = if raw <= 0 {
                return None;
            } else if raw >= 100_000_000_000 {
                raw
            } else if raw >= 1_000_000_000 {
                raw.checked_mul(1_000)?
            } else {
                return None;
            };
            (ms > 86_400_000 && ms <= MAX_REASONABLE_TIMESTAMP_MS).then_some(ms)
        }
        Value::String(s) => chrono::DateTime::parse_from_rfc3339(s.trim())
            .ok()
            .map(|dt| dt.timestamp_millis())
            .filter(|&ms| ms > 86_400_000 && ms <= MAX_REASONABLE_TIMESTAMP_MS),
        _ => None,
    }
}

fn reset(s: Option<&str>) -> Option<i64> {
    s.and_then(|s| parse_timestamp_ms(&Value::String(s.to_string())))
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
    if let Some(extra) = limits.get("extra_usage").filter(|v| v.is_object())
        && let Some(is_enabled) = extra["is_enabled"].as_bool()
    {
        let used_credits = extra["used_credits"]
            .as_f64()
            .filter(|v| v.is_finite() && (0.0..=1_000_000_000.0).contains(v))
            .map(normalize_zero);
        let monthly_limit = extra["monthly_limit"]
            .as_f64()
            .filter(|v| v.is_finite() && (0.0..=1_000_000_000.0).contains(v))
            .map(normalize_zero);
        let utilization_pct = extra["utilization"]
            .as_f64()
            .filter(|v| v.is_finite() && (0.0..=100.0).contains(v))
            .map(normalize_zero);
        probe.extra_usage = Some(ExtraUsage {
            is_enabled,
            used_credits,
            monthly_limit,
            utilization_pct,
        });
    }
    Ok(probe)
}
pub fn parse_antigravity(raw: &str) -> Result<Probe> {
    let mut windows = vec![];
    let mut saw_disabled_gemini_5h = false;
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
        let val_str = parts[2].trim();
        if val_str.eq_ignore_ascii_case("disabled") {
            let g_low = group.to_ascii_lowercase();
            let n_low = name.to_ascii_lowercase();
            ensure!(
                g_low.contains("gemini") && n_low.contains("five hour"),
                "Antigravity reported a disabled quota window."
            );
            saw_disabled_gemini_5h = true;
            continue;
        }
        let key: String = format!("{group}-{name}")
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let percent: f64 = val_str.trim_end_matches('%').parse()?;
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
    if saw_disabled_gemini_5h {
        let weekly_exhausted = windows.iter().any(|w| {
            let low = w.label.to_ascii_lowercase();
            low.contains("gemini") && low.contains("weekly") && w.used_pct >= 99.0
        });
        ensure!(
            weekly_exhausted,
            "Antigravity disabled the 5-hour window without an exhausted weekly window."
        );
    }
    windows.sort_by_key(|w| {
        (
            !w.label.to_lowercase().contains("gemini"),
            !w.label.to_lowercase().contains("five hour"),
        )
    });
    Ok(Probe {
        windows,
        plan: None,
        reset_credits: None,
        extra_usage: None,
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

async fn probe_http_checked(
    provider: Provider,
    config: &Path,
    expected_root: Option<&Path>,
    native: bool,
) -> Result<(Probe, &'static str)> {
    let _permit = PROBES.acquire().await?;
    let concrete = config.canonicalize()?;
    if let Some(expected) = expected_root {
        ensure!(
            concrete == expected,
            "Account alias changed before quota read."
        );
    }
    let res = http::probe(provider, &concrete, native).await;
    ensure!(
        config.canonicalize()? == concrete,
        "Account alias changed during quota read."
    );
    res.map(|p| {
        (
            p,
            if provider == Provider::Antigravity {
                SOURCE_ANTIGRAVITY
            } else {
                SOURCE
            },
        )
    })
}

async fn probe_cli_checked(
    provider: Provider,
    config: &Path,
    expected_root: Option<&Path>,
    native: bool,
) -> Result<(Probe, &'static str)> {
    // Strict lock order: CLI_PROBES -> PROBES so waiting CLI fallbacks never hold PROBES idle.
    let _cli_permit = CLI_PROBES.acquire().await?;
    let _permit = PROBES.acquire().await?;
    let concrete = config.canonicalize()?;
    if let Some(expected) = expected_root {
        ensure!(
            concrete == expected,
            "Account alias changed before quota read."
        );
    }
    let cli_res = isolated::probe(provider, &concrete, native).await;
    ensure!(
        config.canonicalize()? == concrete,
        "Account alias changed during quota read."
    );
    cli_res.map(|p| (p, SOURCE_CLI))
}

async fn probe_with_fallback_checked(
    provider: Provider,
    config: &Path,
    expected_root: Option<&Path>,
    native: bool,
    allow_cli_fallback: bool,
) -> Result<(Probe, &'static str)> {
    let concrete = {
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
                return Ok((result, SOURCE));
            }
            Err(http_err) if allow_cli_fallback && http::is_fallback_eligible(&http_err) => {
                // Drop PROBES before acquiring CLI_PROBES -> PROBES to preserve strict lock order.
                concrete
            }
            Err(http_err) => {
                ensure!(
                    config.canonicalize()? == concrete,
                    "Account alias changed during quota read."
                );
                return Err(http_err);
            }
        }
    };
    probe_cli_checked(provider, config, Some(&concrete), native).await
}

/// Read only the selected concrete account. Background monitoring (`allow_cli_fallback = false`)
/// uses strictly in-process HTTPS. When `allow_cli_fallback = true`, in-process HTTPS runs first
/// and only typed Keychain-locked or HTTP 401/403 failures fall back to an ephemeral,
/// zero-inference isolated CLI probe bounded by `CLI_PROBES`.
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
    cli_attempted_at_ms: i64,
    reset_credits: Option<ResetCredits>,
    extra_usage: Option<ExtraUsage>,
}
impl Cached {
    #[cfg(test)]
    fn update(
        root: PathBuf,
        prior: Option<Self>,
        result: Result<(Probe, &'static str)>,
        now: i64,
    ) -> Self {
        Self::update_with_cli(root, prior, result, now, false)
    }

    fn update_with_cli(
        root: PathBuf,
        prior: Option<Self>,
        result: Result<(Probe, &'static str)>,
        now: i64,
        cli_attempted: bool,
    ) -> Self {
        let prior = prior.filter(|old| old.root == root);
        let prior_cli_at = prior.as_ref().map_or(0, |old| old.cli_attempted_at_ms);
        let error = result.as_ref().err().map(sanitize_error);
        let (limits, plan, confirmed, source, reset_credits, extra_usage) = match result {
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
                probe.reset_credits,
                probe.extra_usage,
            ),
            Err(_) => {
                let (mut limits, plan, src, reset_credits, extra_usage) = prior
                    .map(|old| {
                        (
                            old.limits,
                            old.plan,
                            old.source,
                            old.reset_credits,
                            old.extra_usage,
                        )
                    })
                    .unwrap_or_else(|| (Vec::new(), None, SOURCE, None, None));
                for l in &mut limits {
                    l.unconfirmed = true;
                }
                (limits, plan, false, src, reset_credits, extra_usage)
            }
        };
        let max_observed = limits.iter().map(|l| l.observed_at).max().unwrap_or(0);
        let checked_at_ms = now.max(max_observed);
        let cli_attempted_at_ms = if cli_attempted {
            checked_at_ms
        } else {
            prior_cli_at.clamp(0, checked_at_ms)
        };
        Self {
            root,
            checked: Some(Instant::now()),
            checked_at_ms,
            limits,
            plan,
            confirmed,
            error,
            source,
            cli_attempted_at_ms,
            reset_credits,
            extra_usage,
        }
    }

    fn from_persisted(p: PersistedQuota) -> Option<Self> {
        if p.checked_at_ms <= 0
            || p.cli_attempted_at_ms < 0
            || p.cli_attempted_at_ms > p.checked_at_ms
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
        if let Some(rc) = &p.reset_credits
            && !valid_reset_credits(rc)
        {
            return None;
        }
        if let Some(eu) = &p.extra_usage
            && !valid_extra_usage(eu)
        {
            return None;
        }
        let source = match p.source.as_deref() {
            Some(s) if s == SOURCE_CLI => SOURCE_CLI,
            Some(s) if s == SOURCE_ANTIGRAVITY => SOURCE_ANTIGRAVITY,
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
                && l.reset_at
                    .is_none_or(|r| r > 0 && r <= MAX_REASONABLE_TIMESTAMP_MS)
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
            cli_attempted_at_ms: p.cli_attempted_at_ms,
            reset_credits: p.reset_credits,
            extra_usage: p.extra_usage,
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
            cli_attempted_at_ms: self.cli_attempted_at_ms,
            reset_credits: self.reset_credits.clone(),
            extra_usage: self.extra_usage.clone(),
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

    fn within_cli_backoff(&self, now: i64) -> bool {
        let backoff_ms = i64::try_from(CLI_RETRY_BACKOFF_SECS)
            .unwrap_or(i64::MAX)
            .saturating_mul(1_000);
        self.cli_attempted_at_ms > 0
            && self.cli_attempted_at_ms <= now
            && now.saturating_sub(self.cli_attempted_at_ms) < backoff_ms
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
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum RefreshFilter<'a> {
    #[default]
    All,
    OnlyKey(&'a str),
    StandbyOrUnconfirmed,
}

#[derive(Clone, Copy)]
pub struct RefreshOptions<'a> {
    pub store_root: Option<&'a Path>,
    pub force: bool,
    pub allow_cli_fallback: bool,
    pub only_key: Option<&'a str>,
    pub filter: RefreshFilter<'a>,
    pub standby_quota_secs: u64,
    pub active_defaults: Option<&'a crate::shim::ActiveDefaults>,
}

impl Default for RefreshOptions<'_> {
    fn default() -> Self {
        Self {
            store_root: None,
            force: false,
            allow_cli_fallback: false,
            only_key: None,
            filter: RefreshFilter::All,
            standby_quota_secs: INACTIVE_QUOTA_SECS,
            active_defaults: None,
        }
    }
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
            // Old direct Antigravity observations came from the wrong quota service.
            // Discard them once, including standby readings and private-account entries,
            // so the new reader checks immediately rather than waiting for a daily refresh.
            let account_key = key.strip_prefix("private:").unwrap_or(&key);
            if account_key.starts_with("antigravity:")
                && entry.source.as_deref().is_none_or(|s| s == SOURCE)
            {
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
        let effective_filter = match opts.only_key {
            Some(key) => RefreshFilter::OnlyKey(key),
            None => opts.filter,
        };
        let mut http_jobs = tokio::task::JoinSet::new();
        for account in snapshot.accounts.iter().take(200) {
            let ckey = cache_key(is_private, &account.key);
            match effective_filter {
                RefreshFilter::All => {}
                RefreshFilter::OnlyKey(target) => {
                    if account.key != target {
                        continue;
                    }
                }
                RefreshFilter::StandbyOrUnconfirmed => {
                    let active = is_active_account(account, now)
                        || is_system_default_account(account, is_private, opts.active_defaults);
                    let needs_check = !active
                        || self.cache.get(&ckey).is_none_or(|c| {
                            !c.confirmed || c.limits.is_empty() || has_elapsed_reset(&c.limits, now)
                        });
                    if !needs_check {
                        continue;
                    }
                }
            }
            let harness = account.harness.as_str();
            let Ok(root) = account.root.canonicalize() else {
                continue;
            };
            if !allowed_root(&home_canon, store_profiles_canon.as_deref(), harness, &root) {
                continue;
            }
            let base_interval = settings.get(harness).quota_secs;
            let interval = if is_system_default_account(account, is_private, opts.active_defaults) {
                base_interval
            } else {
                interval_secs_with_standby(account, settings, opts.standby_quota_secs, now)
            };
            if self.cache.get(&ckey).is_some_and(|cached| {
                if opts.force || cached.root != root {
                    return false;
                }
                // After a failed CLI fallback, skip re-probing and idle SQLite writes for the
                // full 15-minute backoff window while preserving the CLI failure message.
                if !cached.confirmed && cached.within_cli_backoff(now) {
                    return true;
                }
                // Trigger an immediate recheck once when a confirmed reset boundary passes,
                // but if we already checked at/after that reset_at, throttle via base_interval.
                let unchecked_elapsed_reset = cached.confirmed
                    && cached.limits.iter().any(|l| {
                        !l.local_budget
                            && !l.unconfirmed
                            && l.reset_at
                                .is_some_and(|r| r <= now && cached.checked_at_ms < r)
                    });
                if unchecked_elapsed_reset {
                    return false;
                }
                // Failed probes or lagging elapsed resets use base_interval instead of 24h.
                let effective = if cached.confirmed && !has_elapsed_reset(&cached.limits, now) {
                    interval
                } else {
                    base_interval
                };
                cached.within_interval(effective, now)
            }) {
                continue;
            }
            let native =
                !is_private && (account.id == "local" || account.id == format!("{harness}-local"));
            let requested = account.root.clone();
            let harness = harness.to_string();
            http_jobs.spawn(async move {
                let result = if let Ok(provider) = harness.parse::<Provider>() {
                    probe_http_checked(provider, &requested, Some(&root), native).await
                } else {
                    let res = other::probe(&harness, &root).await.map(|p| (p, SOURCE));
                    if requested.canonicalize().ok().as_deref() != Some(root.as_path()) {
                        Err(anyhow::anyhow!("Account alias changed during quota read."))
                    } else {
                        res
                    }
                };
                (ckey, root, requested, native, harness, result)
            });
        }

        // Phase 1: Drain ALL fast HTTPS probes first so CLI subprocesses never starve HTTPS.
        let mut dirty = false;
        let mut cli_queue: Vec<(String, PathBuf, PathBuf, bool, Provider)> = Vec::new();
        while let Some(joined) = http_jobs.join_next().await {
            let Ok((ckey, root, requested, native, harness, result)) = joined else {
                continue;
            };
            match result {
                Ok(ok) => {
                    let prior = self.cache.remove(&ckey);
                    self.cache.insert(
                        ckey,
                        Cached::update_with_cli(root, prior, Ok(ok), now, false),
                    );
                    dirty = true;
                }
                Err(http_err) => {
                    let provider_opt = harness.parse::<Provider>().ok();
                    let in_cli_backoff = !opts.force
                        && self
                            .cache
                            .get(&ckey)
                            .is_some_and(|c| c.root == root && c.within_cli_backoff(now));
                    let eligible = opts.allow_cli_fallback
                        && !in_cli_backoff
                        && http::is_fallback_eligible(&http_err)
                        && provider_opt.is_some_and(|p| profiles::executable(p).is_ok());
                    let preserve_cli_confirmed = in_cli_backoff
                        && http::is_fallback_eligible(&http_err)
                        && self.cache.get(&ckey).is_some_and(|c| {
                            c.root == root && c.confirmed && c.source == SOURCE_CLI
                        });
                    if let (true, Some(provider)) = (eligible, provider_opt) {
                        cli_queue.push((ckey, root, requested, native, provider));
                    } else if preserve_cli_confirmed {
                        if let Some(c) = self.cache.get_mut(&ckey) {
                            c.checked = Some(Instant::now());
                        }
                    } else {
                        let prior = self.cache.remove(&ckey);
                        self.cache.insert(
                            ckey,
                            Cached::update_with_cli(root, prior, Err(http_err), now, false),
                        );
                        dirty = true;
                    }
                }
            }
        }

        // Phase 2: Spawn bounded isolated CLI fallbacks only after Phase 1 HTTPS completes
        // (`CLI_PROBES(2) -> PROBES(4)`).
        let mut cli_jobs = tokio::task::JoinSet::new();
        for (ckey, root, requested, native, provider) in cli_queue {
            cli_jobs.spawn(async move {
                let res = probe_cli_checked(provider, &requested, Some(&root), native).await;
                (ckey, root, res)
            });
        }
        while let Some(joined) = cli_jobs.join_next().await {
            let Ok((ckey, root, result)) = joined else {
                continue;
            };
            let cli_now = crate::now_ms();
            let prior = self.cache.remove(&ckey);
            self.cache.insert(
                ckey,
                Cached::update_with_cli(root, prior, result, cli_now, true),
            );
            dirty = true;
        }

        if matches!(effective_filter, RefreshFilter::All) {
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
        let proj_now = crate::now_ms();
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
                a.quota_checked_at = cached.checked_at_ms;
                a.reset_credits = cached.reset_credits.clone();
                a.extra_usage = cached.extra_usage.clone();
                a.quota_status = if cached.confirmed && !cached.limits.is_empty() {
                    if cached.limits.iter().all(|l| l.fresh(proj_now)) {
                        "fresh".into()
                    } else if !is_active_account(a, proj_now)
                        && !has_elapsed_reset(&cached.limits, proj_now)
                    {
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
    #[test]
    fn antigravity_wrong_service_cache_is_discarded_but_verified_sources_keep_their_age() {
        let at = crate::now_ms() - 5_000;
        let make = |source| {
            Cached::update(
                PathBuf::from("/profiles/antigravity"),
                None,
                Ok((
                    Probe {
                        windows: vec![QuotaWindow {
                            key: "weekly".into(),
                            label: "Gemini Models · Weekly Limit".into(),
                            used_pct: 0.0,
                            resets_at_ms: Some(at + 86_400_000),
                        }],
                        ..Default::default()
                    },
                    source,
                )),
                at,
            )
            .to_persisted()
        };
        let mut collector = Collector::default();
        let mut legacy = make(SOURCE);
        legacy.source = None;
        collector.load_persisted(BTreeMap::from([
            ("antigravity:old".into(), make(SOURCE)),
            ("private:antigravity:old".into(), make(SOURCE)),
            ("antigravity:legacy".into(), legacy),
            ("antigravity:current".into(), make(SOURCE_ANTIGRAVITY)),
            ("antigravity:cli".into(), make(SOURCE_CLI)),
            ("codex:unchanged".into(), make(SOURCE)),
        ]));
        let saved = collector.export_persisted();
        assert_eq!(saved.len(), 3);
        for key in ["antigravity:current", "antigravity:cli", "codex:unchanged"] {
            assert_eq!(saved[key].checked_at_ms, at);
            assert_eq!(saved[key].limits[0].observed_at, at);
        }
        assert!(is_trogdor_source(SOURCE_ANTIGRAVITY));
    }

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
                    ..Default::default()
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
                cli_attempted_at_ms: 0,
                reset_credits: None,
                extra_usage: None,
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
                confirmed: true,
                ..Default::default()
            })
            .is_none()
        );
        // Reject time-bomb observed_at > checked_at_ms
        assert!(
            Cached::from_persisted(PersistedQuota {
                root: abs.clone(),
                checked_at_ms: now - 10_000,
                limits: vec![valid_limit(now + 30_000)],
                confirmed: true,
                ..Default::default()
            })
            .is_none()
        );
        // Reject confirmed with empty limits
        assert!(
            Cached::from_persisted(PersistedQuota {
                root: abs.clone(),
                checked_at_ms: now - 10_000,
                limits: vec![],
                confirmed: true,
                ..Default::default()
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
                confirmed: true,
                ..Default::default()
            })
            .is_none()
        );
        // Reject relative path
        assert!(
            Cached::from_persisted(PersistedQuota {
                root: PathBuf::from("relative/path"),
                checked_at_ms: now - 10_000,
                limits: vec![valid_limit(now - 10_000)],
                confirmed: true,
                ..Default::default()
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
                confirmed: true,
                ..Default::default()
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
                confirmed: false,
                error: Some("failed".into()),
                source: Some(SOURCE.into()),
                ..Default::default()
            })
            .is_none()
        );
        // Reject poisoned cli_attempted_at_ms (> checked_at_ms or negative)
        for bad_cli_ts in [-1, now] {
            assert!(
                Cached::from_persisted(PersistedQuota {
                    root: abs.clone(),
                    checked_at_ms: now - 10_000,
                    limits: vec![valid_limit(now - 10_000)],
                    confirmed: true,
                    source: Some(SOURCE.into()),
                    cli_attempted_at_ms: bad_cli_ts,
                    ..Default::default()
                })
                .is_none()
            );
        }
        // Reject poisoned reset_credits and extra_usage in persisted cache
        assert!(
            Cached::from_persisted(PersistedQuota {
                root: abs.clone(),
                checked_at_ms: now - 10_000,
                limits: vec![valid_limit(now - 10_000)],
                confirmed: true,
                reset_credits: Some(ResetCredits {
                    available_count: 9999,
                    items: vec![],
                }),
                ..Default::default()
            })
            .is_none()
        );
        assert!(
            Cached::from_persisted(PersistedQuota {
                root: abs.clone(),
                checked_at_ms: now - 10_000,
                limits: vec![valid_limit(now - 10_000)],
                confirmed: true,
                extra_usage: Some(ExtraUsage {
                    is_enabled: true,
                    used_credits: Some(f64::NAN),
                    monthly_limit: None,
                    utilization_pct: None,
                }),
                ..Default::default()
            })
            .is_none()
        );
        // Valid reset_credits + extra_usage round-trip cleanly
        assert!(
            Cached::from_persisted(PersistedQuota {
                root: abs.clone(),
                checked_at_ms: now - 10_000,
                limits: vec![valid_limit(now - 10_000)],
                confirmed: true,
                reset_credits: Some(ResetCredits {
                    available_count: 2,
                    items: vec![ResetCreditItem {
                        title: "Full reset (Weekly + 5 hr)".into(),
                        status: "available".into(),
                        expires_at_ms: Some(now + 86_400_000),
                    }],
                }),
                extra_usage: Some(ExtraUsage {
                    is_enabled: true,
                    used_credits: Some(12.5),
                    monthly_limit: Some(100.0),
                    utilization_pct: Some(12.5),
                }),
                ..Default::default()
            })
            .is_some()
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
            cli_attempted_at_ms: 0,
            reset_credits: None,
            extra_usage: None,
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

    #[test]
    fn grok_reset_timestamp_parsing_handles_allowlisted_formats_and_never_fabricates() {
        let rfc = other::parse_grok(&json!({
            "config": {
                "creditUsagePercent": 12.5,
                "resetAt": "2027-01-15T00:00:00Z"
            },
            "subscription_tier": "SuperGrok"
        }))
        .unwrap();
        assert!(rfc.windows[0].resets_at_ms.is_some());
        assert_eq!(rfc.plan.as_deref(), Some("SuperGrok"));

        // Root-level epoch seconds fallback
        let epoch_s = other::parse_grok(&json!({
            "creditUsagePercent": 5.0,
            "billing_cycle_end": 1_800_000_000
        }))
        .unwrap();
        assert_eq!(epoch_s.windows[0].resets_at_ms, Some(1_800_000_000_000));

        // Epoch ms inside config
        let epoch_ms = other::parse_grok(&json!({
            "config": {
                "creditUsagePercent": 1.0,
                "periodEnd": 1_800_000_000_000i64
            }
        }))
        .unwrap();
        assert_eq!(epoch_ms.windows[0].resets_at_ms, Some(1_800_000_000_000));

        // Absent or hostile values stay None (never fabricated)
        for bad in [
            json!({"creditUsagePercent": 1.0}),
            json!({"creditUsagePercent": 1.0, "resetAt": "1970-01-01T00:00:00Z"}),
            json!({"creditUsagePercent": 1.0, "resetAt": 42}),
            json!({"creditUsagePercent": 1.0, "resetAt": 99_999_999_999_999i64}),
            json!({"creditUsagePercent": 1.0, "resetAt": "not-a-date"}),
        ] {
            let parsed = other::parse_grok(&bad).unwrap();
            assert_eq!(parsed.windows[0].resets_at_ms, None, "{bad}");
        }
    }

    #[test]
    fn standby_interval_and_fallback_eligibility_are_strictly_bounded() {
        let now = crate::now_ms();
        let settings = crate::refresh::Settings::default();
        let mut standby_acc = crate::crew::Account {
            harness: "claude".into(),
            active: false,
            ..Default::default()
        };
        assert_eq!(
            interval_secs_with_standby(&standby_acc, &settings, 900, now),
            900
        );
        assert_eq!(
            interval_secs_with_standby(&standby_acc, &settings, 3_600, now),
            3_600
        );
        // Out-of-range values clamp safely into 15m..=24h
        assert_eq!(
            interval_secs_with_standby(&standby_acc, &settings, 10, now),
            crate::model::MIN_STANDBY_QUOTA_SECS
        );
        assert_eq!(
            interval_secs_with_standby(&standby_acc, &settings, 999_999, now),
            crate::model::MAX_STANDBY_QUOTA_SECS
        );
        standby_acc.active = true;
        assert_eq!(
            interval_secs_with_standby(&standby_acc, &settings, 3_600, now),
            settings.get("claude").quota_secs
        );

        // Typed FallbackEligible accepts only KeychainLocked and TokenUnauthorized(401/403).
        assert!(http::is_fallback_eligible(&anyhow::Error::new(
            http::FallbackEligible::KeychainLocked("locked".into())
        )));
        assert!(http::is_fallback_eligible(&anyhow::Error::new(
            http::FallbackEligible::TokenUnauthorized { status: 401 }
        )));
        assert!(!http::is_fallback_eligible(&anyhow::anyhow!(
            "Provider quota unavailable (HTTP 429)."
        )));
        assert!(!http::is_fallback_eligible(&anyhow::anyhow!(
            "Provider quota unavailable (HTTP 500)."
        )));
    }

    #[tokio::test]
    async fn elapsed_reset_degrades_standby_and_standby_filter_preserves_cache() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().canonicalize().unwrap();
        let active_root = home.join(".codex-active");
        let standby_root = home.join(".codex-standby");
        std::fs::create_dir(&active_root).unwrap();
        std::fs::create_dir(&standby_root).unwrap();
        let now = crate::now_ms();
        let four_hours_ago = now - 4 * 3_600 * 1_000;

        let mut collector = Collector::default();
        // Active account with fresh quota
        collector.cache.insert(
            "codex:active".into(),
            Cached {
                root: active_root.clone(),
                checked: Some(Instant::now()),
                checked_at_ms: now - 5_000,
                limits: vec![crate::usage::Limit {
                    label: "Weekly".into(),
                    used_pct: 18.0,
                    reset_at: Some(now + 86_400_000),
                    observed_at: now - 5_000,
                    local_budget: false,
                    unconfirmed: false,
                }],
                plan: None,
                confirmed: true,
                error: None,
                source: SOURCE,
                cli_attempted_at_ms: 0,
                reset_credits: None,
                extra_usage: None,
            },
        );
        // Standby account whose reset_at has already elapsed (past now)
        collector.cache.insert(
            "codex:standby".into(),
            Cached {
                root: standby_root.clone(),
                checked: None,
                checked_at_ms: four_hours_ago,
                limits: vec![crate::usage::Limit {
                    label: "Weekly".into(),
                    used_pct: 55.0,
                    reset_at: Some(now - 60_000),
                    observed_at: four_hours_ago,
                    local_budget: false,
                    unconfirmed: false,
                }],
                plan: None,
                confirmed: true,
                error: None,
                source: SOURCE,
                cli_attempted_at_ms: 0,
                reset_credits: None,
                extra_usage: None,
            },
        );
        assert!(has_elapsed_reset(
            &collector.cache["codex:standby"].limits,
            now
        ));

        // Running StandbyOrUnconfirmed with only standby in snapshot must NOT evict codex:active.
        let mut snap = crate::crew::Snapshot {
            accounts: vec![crate::crew::Account {
                key: "codex:standby".into(),
                id: "standby".into(),
                harness: "codex".into(),
                active: false,
                root: standby_root.clone(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let settings = crate::refresh::Settings::default();
        let dirty = collector
            .refresh_with_options(
                &mut snap,
                &home,
                &settings,
                RefreshOptions {
                    filter: RefreshFilter::StandbyOrUnconfirmed,
                    standby_quota_secs: 86_400,
                    ..Default::default()
                },
            )
            .await;
        // Elapsed reset triggered a recheck (which fails with no creds in temp dir), marking dirty=true
        // and preserving codex:active in cache.
        assert!(dirty);
        assert!(collector.cache.contains_key("codex:active"));
        assert!(snap.accounts[0].quota_checked_at >= now);
        assert!(snap.accounts[0].quota_status.starts_with("stale"));

        // Second poll right away MUST NOT re-probe or mark dirty (zero 5s poll storm!).
        let dirty_second = collector
            .refresh_with_options(
                &mut snap,
                &home,
                &settings,
                RefreshOptions {
                    filter: RefreshFilter::StandbyOrUnconfirmed,
                    standby_quota_secs: 86_400,
                    ..Default::default()
                },
            )
            .await;
        assert!(!dirty_second);
    }

    #[tokio::test]
    async fn lagging_elapsed_reset_and_cli_backoff_prevent_idle_storms_and_handle_clock_skew() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().canonicalize().unwrap();
        let lag_root = home.join(".codex-lag");
        let cli_root = home.join(".claude-locked");
        std::fs::create_dir(&lag_root).unwrap();
        std::fs::create_dir(&cli_root).unwrap();
        let now = crate::now_ms();

        let mut collector = Collector::default();
        // Confirmed entry just checked at `now`, whose provider reset_at still lags `now`.
        collector.cache.insert(
            "codex:lag".into(),
            Cached {
                root: lag_root.clone(),
                checked: Some(Instant::now()),
                checked_at_ms: now,
                limits: vec![crate::usage::Limit {
                    label: "Weekly".into(),
                    used_pct: 10.0,
                    reset_at: Some(now - 5_000),
                    observed_at: now,
                    local_budget: false,
                    unconfirmed: false,
                }],
                plan: None,
                confirmed: true,
                error: None,
                source: SOURCE,
                cli_attempted_at_ms: 0,
                reset_credits: None,
                extra_usage: None,
            },
        );
        // Failed CLI fallback within 900s CLI_RETRY_BACKOFF_SECS window, even though checked >45s ago.
        collector.cache.insert(
            "claude:locked".into(),
            Cached {
                root: cli_root.clone(),
                checked: Some(Instant::now() - Duration::from_secs(120)),
                checked_at_ms: now - 120_000,
                limits: vec![],
                plan: None,
                confirmed: false,
                error: Some("Isolated CLI probe timed out.".into()),
                source: SOURCE_CLI,
                cli_attempted_at_ms: now - 120_000,
                reset_credits: None,
                extra_usage: None,
            },
        );

        let mut snap = crate::crew::Snapshot {
            accounts: vec![
                crate::crew::Account {
                    key: "codex:lag".into(),
                    id: "lag".into(),
                    harness: "codex".into(),
                    active: false,
                    root: lag_root,
                    ..Default::default()
                },
                crate::crew::Account {
                    key: "claude:locked".into(),
                    id: "locked".into(),
                    harness: "claude".into(),
                    active: false,
                    root: cli_root.clone(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let settings = crate::refresh::Settings::default(); // base_interval = 45s
        let dirty = collector
            .refresh_with_options(
                &mut snap,
                &home,
                &settings,
                RefreshOptions {
                    allow_cli_fallback: true,
                    ..Default::default()
                },
            )
            .await;
        // Neither lagging reset (checked at `now`) nor CLI-backed-off account may trigger probes/writes.
        assert!(!dirty);
        assert_eq!(
            collector.cache["claude:locked"].error.as_deref(),
            Some("Isolated CLI probe timed out.")
        );

        // Backward wall-clock jump (NTP step back) must still produce a valid PersistedQuota.
        let first = Cached::update_with_cli(
            cli_root.clone(),
            None,
            Err(anyhow::anyhow!("cli failed")),
            20_000,
            true,
        );
        let second = Cached::update_with_cli(
            cli_root,
            Some(first),
            Err(anyhow::anyhow!("http failed")),
            18_000,
            false,
        );
        let persisted = second.to_persisted();
        assert!(persisted.cli_attempted_at_ms <= persisted.checked_at_ms);
        assert!(Cached::from_persisted(persisted).is_some());
    }

    #[tokio::test]
    async fn system_default_account_polls_on_active_cadence_instead_of_standby() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().canonicalize().unwrap();
        let alt_root = home.join(".codex-alt");
        std::fs::create_dir_all(&alt_root).unwrap();

        let now = crate::now_ms();
        let mut collector = Collector::default();
        // Seed a confirmed cache entry 120s old: newer than 3600s standby, older than 45s base_interval.
        collector.cache.insert(
            "codex:alt".into(),
            Cached {
                root: alt_root.clone(),
                checked: None,
                checked_at_ms: now - 120_000,
                limits: vec![crate::usage::Limit {
                    label: "5-hour · All models".into(),
                    used_pct: 5.0,
                    reset_at: Some(now + 3_600_000),
                    observed_at: now - 120_000,
                    local_budget: false,
                    unconfirmed: false,
                }],
                plan: None,
                confirmed: true,
                error: None,
                source: SOURCE,
                cli_attempted_at_ms: 0,
                reset_credits: None,
                extra_usage: None,
            },
        );
        let mk_snap = || crate::crew::Snapshot {
            accounts: vec![crate::crew::Account {
                key: "codex:alt".into(),
                id: "alt".into(),
                harness: "codex".into(),
                active: false,
                root: alt_root.clone(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let settings = crate::refresh::Settings::default(); // codex base = 45s

        // Without active_defaults, standby 3600s cadence skips re-probing (dirty = false).
        let mut snap1 = mk_snap();
        let dirty_standby = collector
            .refresh_with_options(
                &mut snap1,
                &home,
                &settings,
                RefreshOptions {
                    standby_quota_secs: 3_600,
                    ..Default::default()
                },
            )
            .await;
        assert!(!dirty_standby);

        // Once pinned as system default, active 45s cadence applies and triggers an immediate refresh!
        let mut defaults = crate::shim::ActiveDefaults::empty(now);
        defaults.tools.insert(
            "codex".into(),
            crate::shim::ToolDefault {
                account_key: "crew:codex:alt".into(),
                label: "Codex · alt".into(),
                env_home: alt_root.clone(),
                config_root: alt_root.clone(),
                set_at_ms: now,
            },
        );
        assert!(is_system_default_account(
            &snap1.accounts[0],
            false,
            Some(&defaults)
        ));
        let mut snap2 = mk_snap();
        let dirty_default = collector
            .refresh_with_options(
                &mut snap2,
                &home,
                &settings,
                RefreshOptions {
                    standby_quota_secs: 3_600,
                    active_defaults: Some(&defaults),
                    ..Default::default()
                },
            )
            .await;
        assert!(dirty_default);
    }

    #[test]
    fn parse_antigravity_cli_handles_disabled_5h_only_when_weekly_exhausted() {
        let exhausted_raw = "\
Gemini Models\tWeekly Limit Remaining\t0%\t2026-12-04T08:15:14Z\n\
Gemini Models\tFive Hour Limit Remaining\tdisabled\t\n\
Claude and GPT models\tWeekly Limit Remaining\t100%\t1970-01-01T00:00:00Z\n\
Claude and GPT models\tFive Hour Limit Remaining\t100%\t1970-01-01T00:00:00Z\n";
        let parsed = parse_antigravity(exhausted_raw).unwrap();
        assert_eq!(parsed.windows[0].label, "Gemini Models · Weekly Limit");
        assert_eq!(parsed.windows[0].used_pct, 100.0);

        // Disabled 5h while weekly is NOT exhausted must fail closed.
        let healthy_disabled_5h = "\
Gemini Models\tWeekly Limit Remaining\t50%\t2026-12-04T08:15:14Z\n\
Gemini Models\tFive Hour Limit Remaining\tdisabled\t\n";
        assert!(parse_antigravity(healthy_disabled_5h).is_err());

        // Disabled weekly must always fail closed.
        let disabled_weekly = "\
Gemini Models\tWeekly Limit Remaining\tdisabled\t\n\
Gemini Models\tFive Hour Limit Remaining\t100%\t2026-12-04T08:15:14Z\n";
        assert!(parse_antigravity(disabled_weekly).is_err());
    }
}
