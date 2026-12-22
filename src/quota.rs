//! Trogdor-owned quota readers. HTTPS first, with an explicitly enabled, isolated
//! Claude client fallback for authentication failures. Four total probes, two native clients.
mod http;
mod native_antigravity;
pub(crate) mod native_claude;
mod other;
use crate::credentials::KeychainAccess;
pub use http::CredentialMetadata;
pub use native_claude::{ClaudeAccountIdentity, read_account_identity as claude_account_identity};

/// Recognize current and pre-upgrade access errors without exposing secret data.
pub fn needs_keychain_access(status: &str) -> bool {
    cfg!(target_os = "macos")
        && (status.contains(crate::credentials::KEYCHAIN_ACCESS_REQUIRED)
            || status.contains("Credential access is locked or not granted to Trogdor"))
}

pub fn is_rate_limited(status: &str) -> bool {
    status.contains("HTTP 429")
}

pub fn is_quota_forbidden(status: &str) -> bool {
    status.contains("HTTP 403")
}

pub fn is_antigravity_refresh_pending(status: &str) -> bool {
    status.contains("Antigravity 60m session token expired")
}

/// True when a quota status indicates the account's CLI session/token expired or needs
/// re-authentication via its native CLI (`Launch CLI`). Strictly excludes transient rate
/// limits (`HTTP 429`) and macOS Keychain ACL prompts (`Allow Keychain access`).
pub fn needs_reauth(status: &str) -> bool {
    if status.is_empty() || is_rate_limited(status) || needs_keychain_access(status) {
        return false;
    }
    if is_antigravity_refresh_pending(status) || is_quota_forbidden(status) {
        return true;
    }
    let lower = status.to_ascii_lowercase();
    lower == "auth_required"
        || lower.contains("http 401")
        || lower.contains("sign-in expired")
        || lower.contains("unauthorized")
        || lower.contains("sign-in is required")
        || lower.contains("sign-in is unavailable")
        || lower.contains("sign-in not found")
        || lower.contains("no readable sign-in")
        || lower.contains("profile folder does not exist")
        || lower.contains("click launch cli")
}

/// Short human-readable re-auth reason for banners and account prompts.
pub fn reauth_reason(status: &str) -> &'static str {
    if is_antigravity_refresh_pending(status) {
        "60m session token expired"
    } else if status.contains("Profile folder does not exist") {
        "profile folder missing"
    } else if is_quota_forbidden(status) {
        "provider denied access (HTTP 403)"
    } else {
        let lower = status.to_ascii_lowercase();
        if lower.contains("http 401")
            || lower.contains("sign-in expired")
            || lower.contains("unauthorized")
        {
            "session expired or unauthorized"
        } else {
            "sign-in required"
        }
    }
}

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
static NATIVE_PROBES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
const NATIVE_RETRY_SECS: u64 = 900;
const REFRESH_PENDING_RETRY_SECS: u64 = 600;
const MAX_BYTES: usize = 256 * 1024;
const MAX_RETRY_DELAY_MS: i64 = 86_400_000;
pub const SOURCE: &str = "Trogdor · direct quota API";
pub const SOURCE_ANTIGRAVITY: &str = "Trogdor · Antigravity quota API";
// Historical provenance only; CLI observations are rejected when restoring the cache.
pub const SOURCE_CLI: &str = "Trogdor · isolated CLI quota probe";
pub const SOURCE_NATIVE_CLAUDE: &str = "Trogdor · native Claude quota";

pub fn is_trogdor_source(source: &str) -> bool {
    source == SOURCE
        || source == SOURCE_CLI
        || source == SOURCE_ANTIGRAVITY
        || source == SOURCE_NATIVE_CLAUDE
}

/// Inactive standby accounts default to a 30-minute check-in cadence (`DEFAULT_STANDBY_QUOTA_SECS`)
/// so connected sessions stay actively monitored, keep native CLI tokens fresh, and surface
/// expired sign-ins promptly. Standby readings still cannot authorize automatic routing without a fresh check.
pub const INACTIVE_QUOTA_SECS: u64 = crate::model::DEFAULT_STANDBY_QUOTA_SECS;

/// Single banked quota-reset credit (e.g., Claude `cedar_ember`, Codex
/// `/backend-api/wham/rate-limit-reset-credits`, Antigravity `bankedResets`).
/// Strictly read-only observational metadata; Trogdor never redeems reset credits automatically.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResetCreditItem {
    pub title: String,
    pub status: String,
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_count: Option<u32>,
}

/// Server-reported banked quota reset credits for an account (Claude, Codex, Antigravity).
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
                && item
                    .remaining_count
                    .is_none_or(|c| (1..=1_000).contains(&c))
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

fn clean_credit_text(raw: &str, max_bytes: usize) -> Option<String> {
    let mut cleaned = String::new();
    for c in raw.chars() {
        if is_unsafe_quota_char(c) {
            continue;
        }
        if cleaned.len() + c.len_utf8() > max_bytes {
            break;
        }
        cleaned.push(c);
    }
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn format_reset_type_title(raw: &str) -> Option<String> {
    let cleaned = clean_credit_text(raw, 64)?;
    let lower = cleaned.to_ascii_lowercase();
    let label = match lower.as_str() {
        "five_hour" | "five-hour" | "5h" | "5_hour" | "session" => "5-hour reset".to_string(),
        "weekly" | "seven_day" | "seven-day" | "7d" => "Weekly reset".to_string(),
        "daily" => "Daily reset".to_string(),
        "full" | "all" => "Full reset".to_string(),
        "rate_limit" | "rate-limit" => "Rate limit reset".to_string(),
        _ => {
            let spaced = cleaned.replace(['_', '-'], " ");
            let mut chars = spaced.chars();
            let first = chars.next()?;
            format!("{}{}", first.to_uppercase(), chars.as_str())
        }
    };
    clean_credit_text(&label, 80)
}

/// Strictly read-only parser for provider reset-credit objects (e.g., Codex
/// `/backend-api/wham/rate-limit-reset-credits` or embedded provider reset-credit blocks).
pub(super) fn parse_reset_credits(data: &Value, now_ms: i64) -> Result<ResetCredits> {
    ensure!(data.is_object(), "Invalid reset credits payload.");
    let mut avail_items = Vec::new();
    let mut other_items = Vec::new();
    let mut counted_available: u32 = 0;
    let list = ["credits", "items", "grants", "tokens"]
        .iter()
        .find_map(|k| data.get(*k).and_then(Value::as_array));
    if let Some(arr) = list {
        ensure!(arr.len() <= 64, "Too many reset credits reported.");
        for item in arr {
            if !item.is_object() {
                continue;
            }
            let expires_at_ms = ["expires_at", "expiresAt", "usable_until", "usableUntil"]
                .iter()
                .find_map(|k| item.get(*k).and_then(parse_timestamp_ms));
            let explicit_status = item
                .get("status")
                .or_else(|| item.get("state"))
                .and_then(Value::as_str)
                .and_then(|s| clean_credit_text(s, 32))
                .map(|s| s.to_ascii_lowercase());
            let status = match explicit_status {
                Some(s) => s,
                None => {
                    let was_used = [
                        "redeemed_at",
                        "redeemedAt",
                        "used_at",
                        "usedAt",
                        "consumed_at",
                        "consumedAt",
                    ]
                    .iter()
                    .any(|k| item.get(*k).is_some_and(|v| !v.is_null()));
                    if was_used {
                        "redeemed".into()
                    } else if expires_at_ms.is_some_and(|exp| exp <= now_ms) {
                        "expired".into()
                    } else {
                        "available".into()
                    }
                }
            };
            let title = ["title", "name", "label", "description"]
                .iter()
                .find_map(|k| item.get(*k).and_then(Value::as_str))
                .and_then(|s| clean_credit_text(s, 80))
                .or_else(|| {
                    ["reset_type", "resetType"]
                        .iter()
                        .find_map(|k| item.get(*k).and_then(Value::as_str))
                        .and_then(format_reset_type_title)
                })
                .unwrap_or_else(|| "Quota reset credit".into());
            let item_count_raw = [
                "remaining_count",
                "remainingCount",
                "resets_left",
                "resetsLeft",
            ]
            .iter()
            .find_map(|k| item.get(*k).filter(|v| !v.is_null()));
            let item_weight = match item_count_raw {
                Some(v) => {
                    let n = v.as_u64().context("Invalid reset credit item count.")?;
                    u32::try_from(n)
                        .ok()
                        .filter(|&c| c <= 1_000)
                        .context("Out-of-range reset credit item count.")?
                }
                None => 1,
            };
            let is_unexpired_avail = status == "available"
                && item_weight > 0
                && expires_at_ms.is_none_or(|exp| exp > now_ms);
            let parsed = ResetCreditItem {
                title,
                status,
                expires_at_ms,
                remaining_count: (item_weight > 1).then_some(item_weight),
            };
            if is_unexpired_avail {
                counted_available = counted_available.saturating_add(item_weight);
                if avail_items.len() < 16 {
                    avail_items.push(parsed);
                }
            } else if other_items.len() < 16 {
                other_items.push(parsed);
            }
        }
    }
    let mut items = avail_items;
    let remaining_slots = 16usize.saturating_sub(items.len());
    items.extend(other_items.into_iter().take(remaining_slots));

    let count_field = [
        "available_count",
        "availableCount",
        "applicable_available_count",
        "applicableAvailableCount",
        "remaining_count",
        "remainingCount",
        "resets_available",
        "resetsAvailable",
        "count",
    ]
    .iter()
    .find_map(|k| data.get(*k).filter(|v| !v.is_null()));
    let available_count = match count_field {
        Some(v) => {
            let n = v
                .as_u64()
                .context("Invalid reset credits available_count.")?;
            u32::try_from(n)
                .ok()
                .filter(|&c| c <= 1_000)
                .context("Out-of-range reset credits count.")?
        }
        None if list.is_some() => counted_available,
        None => anyhow::bail!("Missing reset credits count."),
    };
    let rc = ResetCredits {
        available_count,
        items,
    };
    ensure!(valid_reset_credits(&rc), "Invalid reset credits.");
    Ok(rc)
}

/// Strictly read-only parser for Claude's `cedar_ember` reset-grant block returned by
/// `GET https://api.anthropic.com/api/oauth/usage?cedar_ember=1&skip_spend=1`.
pub(super) fn parse_claude_cedar_ember(data: &Value, now_ms: i64) -> Option<ResetCredits> {
    let ember = data.get("cedar_ember")?.as_object()?;
    if ember.get("eligible").and_then(Value::as_bool) == Some(false) {
        return Some(ResetCredits {
            available_count: 0,
            items: Vec::new(),
        });
    }
    let grants = match ember.get("grants") {
        Some(Value::Array(arr)) => arr,
        Some(Value::Null) | None => {
            return Some(ResetCredits {
                available_count: 0,
                items: Vec::new(),
            });
        }
        Some(_) => return None,
    };
    if grants.len() > 64 {
        return None;
    }
    let mut avail_items = Vec::new();
    let mut other_items = Vec::new();
    let mut total_available: u32 = 0;
    for grant in grants {
        let Some(obj) = grant.as_object() else {
            continue;
        };
        let paused = obj.get("paused").and_then(Value::as_bool).unwrap_or(false);
        let resets_left_u64 = match obj
            .get("resets_left")
            .or_else(|| obj.get("resetsLeft"))
            .filter(|v| !v.is_null())
        {
            Some(v) => v.as_u64()?,
            None => 0,
        };
        if resets_left_u64 > 1_000 {
            return None;
        }
        let resets_left = resets_left_u64 as u32;
        let ends_at_ms = obj
            .get("ends_at")
            .or_else(|| obj.get("endsAt"))
            .and_then(parse_timestamp_ms);
        let is_unexpired = ends_at_ms.is_none_or(|t| t > now_ms);
        let is_active = !paused && resets_left > 0 && is_unexpired;

        let title = obj
            .get("label")
            .and_then(Value::as_str)
            .and_then(|s| clean_credit_text(s, 80))
            .unwrap_or_else(|| {
                if obj
                    .get("gives_back_weekly")
                    .or_else(|| obj.get("givesBackWeekly"))
                    .and_then(Value::as_bool)
                    == Some(true)
                {
                    return "Fable reset".into();
                }
                match obj.get("type").and_then(Value::as_str) {
                    Some("session") => "5-hour reset".into(),
                    Some("weekly") => "Weekly reset".into(),
                    Some("full") => "Full reset".into(),
                    _ => {
                        let clears = obj.get("clears").and_then(Value::as_array);
                        let has_5h = clears
                            .is_some_and(|a| a.iter().any(|v| v.as_str() == Some("five_hour")));
                        let has_7d = clears
                            .is_some_and(|a| a.iter().any(|v| v.as_str() == Some("seven_day")));
                        match (has_5h, has_7d) {
                            (true, true) => "Full reset".into(),
                            (true, false) => "5-hour reset".into(),
                            (false, true) => "Weekly reset".into(),
                            (false, false) => "Claude reset".into(),
                        }
                    }
                }
            });
        let status = if is_active {
            "available"
        } else if paused {
            "paused"
        } else if !is_unexpired {
            "expired"
        } else {
            "used"
        };
        let parsed = ResetCreditItem {
            title,
            status: status.into(),
            expires_at_ms: ends_at_ms,
            remaining_count: (is_active && resets_left > 1).then_some(resets_left),
        };
        if is_active {
            total_available = total_available.checked_add(resets_left)?;
            if total_available > 1_000 {
                return None;
            }
            if avail_items.len() < 16 {
                avail_items.push(parsed);
            }
        } else if other_items.len() < 16 {
            other_items.push(parsed);
        }
    }
    let mut items = avail_items;
    let remaining_slots = 16usize.saturating_sub(items.len());
    items.extend(other_items.into_iter().take(remaining_slots));
    let rc = ResetCredits {
        available_count: total_available,
        items,
    };
    valid_reset_credits(&rc).then_some(rc)
}

/// Strictly read-only parser for Antigravity `RetrieveUserQuotaSummaryResponse.bankedResets`
/// (`repeated QuotaSummaryBankedReset`). Proto3 JSON omits empty repeated fields, so an
/// absent or null `bankedResets` on a valid summary response represents 0 banked resets.
pub(super) fn parse_antigravity_banked_resets(data: &Value, now_ms: i64) -> Result<ResetCredits> {
    let raw = data
        .get("bankedResets")
        .or_else(|| data.get("banked_resets"));
    let Some(val) = raw.filter(|v| !v.is_null()) else {
        return Ok(ResetCredits {
            available_count: 0,
            items: Vec::new(),
        });
    };
    if val.is_object() {
        return parse_reset_credits(val, now_ms);
    }
    let arr = val
        .as_array()
        .context("Invalid Antigravity bankedResets payload.")?;
    ensure!(arr.len() <= 64, "Too many banked resets reported.");
    let mut avail_items = Vec::new();
    let mut other_items = Vec::new();
    let mut total_available: u32 = 0;
    for entry in arr {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let title = ["displayLabel", "display_label", "title", "label"]
            .iter()
            .find_map(|k| obj.get(*k).and_then(Value::as_str))
            .and_then(|s| clean_credit_text(s, 80))
            .unwrap_or_else(|| "Banked quota reset".into());
        let expires_at_ms = ["expireTime", "expire_time", "expiresAt", "expires_at"]
            .iter()
            .find_map(|k| obj.get(*k).and_then(parse_timestamp_ms));
        let claimable = obj
            .get("claimable")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let ineligible_reason = obj
            .get("ineligibleReason")
            .or_else(|| obj.get("ineligible_reason"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let is_plan_manager_only = ineligible_reason.ends_with("PLAN_MANAGER_ONLY");
        let is_below_threshold = ineligible_reason.ends_with("USAGE_BELOW_THRESHOLD");
        let count: u32 = match obj
            .get("remainingCount")
            .or_else(|| obj.get("remaining_count"))
            .filter(|v| !v.is_null())
        {
            Some(v) => {
                let n = v
                    .as_u64()
                    .context("Invalid Antigravity banked reset remainingCount.")?;
                u32::try_from(n)
                    .ok()
                    .filter(|&c| c <= 1_000)
                    .context("Out-of-range Antigravity banked reset remainingCount.")?
            }
            None if claimable || is_below_threshold => 1,
            None => 0,
        };
        let is_unexpired = expires_at_ms.is_none_or(|t| t > now_ms);
        let is_active = !is_plan_manager_only && count > 0 && is_unexpired;
        let status = if is_active {
            "available"
        } else if is_plan_manager_only {
            "plan_manager_only"
        } else if !is_unexpired {
            "expired"
        } else {
            "unavailable"
        };
        let parsed = ResetCreditItem {
            title,
            status: status.into(),
            expires_at_ms,
            remaining_count: (is_active && count > 1).then_some(count),
        };
        if is_active {
            total_available = total_available
                .checked_add(count)
                .filter(|&c| c <= 1_000)
                .context("Out-of-range Antigravity banked reset total.")?;
            if avail_items.len() < 16 {
                avail_items.push(parsed);
            }
        } else if other_items.len() < 16 {
            other_items.push(parsed);
        }
    }
    let mut items = avail_items;
    let remaining_slots = 16usize.saturating_sub(items.len());
    items.extend(other_items.into_iter().take(remaining_slots));
    let rc = ResetCredits {
        available_count: total_available,
        items,
    };
    ensure!(
        valid_reset_credits(&rc),
        "Invalid Antigravity banked resets."
    );
    Ok(rc)
}

/// Optional read-only extraction of embedded provider reset credits without ever fabricating data.
pub(super) fn parse_embedded_reset_credits(data: &Value, now_ms: i64) -> Option<ResetCredits> {
    const KEYS: &[&str] = &[
        "rate_limit_reset_credits",
        "rateLimitResetCredits",
        "reset_credits",
        "resetCredits",
        "banked_resets",
        "bankedResets",
        "reset_tokens",
        "resetTokens",
    ];
    for key in KEYS {
        let Some(v) = data.get(*key) else {
            continue;
        };
        if v.is_null() {
            continue;
        }
        if let Some(n) = v.as_u64()
            && let Ok(c) = u32::try_from(n)
            && c <= 1_000
        {
            return Some(ResetCredits {
                available_count: c,
                items: Vec::new(),
            });
        }
        if let Ok(rc) = parse_reset_credits(v, now_ms) {
            return Some(rc);
        }
    }
    None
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
    // Legacy cache field, read for validation only; no longer controls retries.
    pub cli_attempted_at_ms: i64,
    #[serde(default)]
    pub reset_credits: Option<ResetCredits>,
    #[serde(default)]
    pub extra_usage: Option<ExtraUsage>,
    #[serde(default)]
    pub retry_at_ms: i64,
    #[serde(default)]
    pub rate_limit_attempts: u8,
    #[serde(default)]
    pub native_attempted_at_ms: i64,
    #[serde(default)]
    pub session_refresh_attempted_at_ms: i64,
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

/// True when `active-defaults.json` has no override for `account`'s tool, so `trogdor shim`
/// passes through to the user's native local profile (`home.join(tool.native_rel())`).
fn is_implicit_native_default_account_with_canon(
    account: &crate::crew::Account,
    is_private: bool,
    home_canon: &Path,
    account_root_canon: Option<&Path>,
    native_root_canon: Option<&Path>,
    defaults: Option<&crate::shim::ActiveDefaults>,
) -> bool {
    if is_private {
        return false;
    }
    let Some(defaults) = defaults else {
        return false;
    };
    let Some(tool) = crate::shim::ShimTool::parse(&account.harness) else {
        return false;
    };
    if defaults.get(tool).is_some() {
        return false;
    }
    let native = home_canon.join(tool.native_rel());
    if account.root == native {
        return true;
    }
    match (account_root_canon, native_root_canon) {
        (Some(a), Some(b)) => a == b,
        (Some(a), None) => a == native,
        _ => false,
    }
}

pub fn is_implicit_native_default_account(
    account: &crate::crew::Account,
    is_private: bool,
    home_canon: &Path,
    defaults: Option<&crate::shim::ActiveDefaults>,
) -> bool {
    if is_private {
        return false;
    }
    let Some(tool) = crate::shim::ShimTool::parse(&account.harness) else {
        return false;
    };
    let native = home_canon.join(tool.native_rel());
    if account.root == native {
        return is_implicit_native_default_account_with_canon(
            account, is_private, home_canon, None, None, defaults,
        );
    }
    let acct_canon = account.root.canonicalize().ok();
    let nat_canon = native.canonicalize().ok();
    is_implicit_native_default_account_with_canon(
        account,
        is_private,
        home_canon,
        acct_canon.as_deref(),
        nat_canon.as_deref(),
        defaults,
    )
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
    /// Native get_usage can return cached values without an observation timestamp.
    pub unconfirmed: bool,
    /// Original timestamp from the same account's native snapshot, never the probe finish time.
    pub observed_at_ms: Option<i64>,
}
fn label(s: &str) -> Result<String> {
    ensure!(
        !s.is_empty() && s.len() <= 64 && !s.contains('@') && !s.chars().any(char::is_control),
        "Invalid quota label."
    );
    Ok(s.into())
}
const MAX_REASONABLE_TIMESTAMP_MS: i64 = 32_503_680_000_000; // year 3000 UTC

pub(crate) fn valid_timestamp_ms(ms: i64) -> Option<i64> {
    (ms > 86_400_000 && ms <= MAX_REASONABLE_TIMESTAMP_MS).then_some(ms)
}

pub(super) fn parse_timestamp_ms(v: &Value) -> Option<i64> {
    let parse_int = |raw: i64| -> Option<i64> {
        let ms = if raw <= 0 {
            return None;
        } else if raw >= 100_000_000_000 {
            raw
        } else if raw >= 1_000_000_000 {
            raw.checked_mul(1_000)?
        } else {
            return None;
        };
        valid_timestamp_ms(ms)
    };
    match v {
        Value::Number(n) => {
            let raw = n.as_i64().or_else(|| {
                let f = n.as_f64()?;
                (f.is_finite() && f >= 0.0 && f <= MAX_REASONABLE_TIMESTAMP_MS as f64)
                    .then_some(f as i64)
            })?;
            parse_int(raw)
        }
        Value::String(s) => {
            let trimmed = s.trim();
            if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
                return trimmed.parse::<i64>().ok().and_then(parse_int);
            }
            chrono::DateTime::parse_from_rfc3339(trimmed)
                .ok()
                .map(|dt| dt.timestamp_millis())
                .and_then(valid_timestamp_ms)
        }
        _ => None,
    }
}

pub fn parse_antigravity_api(data: &Value) -> Result<Probe> {
    http::parse_antigravity(data)
}

pub fn parse_codex_api(data: &Value) -> Result<Probe> {
    http::parse_codex(data)
}

pub fn parse_codex_reset_credits(data: &Value, now_ms: i64) -> Result<ResetCredits> {
    http::parse_codex_reset_credits(data, now_ms)
}

pub fn parse_grok(data: &Value) -> Result<Probe> {
    other::parse_grok(data)
}

pub fn parse_grok_cursor(data: &Value) -> Result<Probe> {
    other::parse_grok_cursor(data)
}

fn reset(s: Option<&str>) -> Option<i64> {
    s.and_then(|s| parse_timestamp_ms(&Value::String(s.to_string())))
}

pub fn is_five_hour_window(label: &str) -> bool {
    let label = label.to_ascii_lowercase();
    ["5-hour", "5 hour", "five hour", "5h"]
        .iter()
        .any(|s| label.contains(s))
}

/// Antigravity can report now + one full window for unused quota, advancing on
/// every read. Conservatively label that shape as an estimate; preserve the raw
/// date, quota and observation time, including when a real new window matches it.
pub fn reset_is_estimate(harness: &str, limit: &crate::usage::Limit) -> bool {
    if harness != "antigravity" || limit.local_budget || limit.used_pct != 0.0 {
        return false;
    }
    let Some(at) = limit.reset_at else {
        return false;
    };
    let label = limit.label.to_ascii_lowercase();
    let duration = if label.contains("weekly") {
        Some(7 * 86_400_000)
    } else if is_five_hour_window(&label) {
        Some(5 * 3_600_000)
    } else {
        None
    };
    // Six-second HTTP deadline plus timestamp precision and scheduling allowance.
    limit.observed_at > 0
        && duration
            .and_then(|ms| limit.observed_at.checked_add(ms))
            .is_some_and(|expected| at.abs_diff(expected) <= 10_000)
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
fn claude_pct(v: &Value, precise_key: &str, coarse_key: &str) -> Result<Option<(f64, bool)>> {
    if let Some(raw) = v.get(precise_key).filter(|val| !val.is_null()) {
        let p = raw.as_f64().context("Invalid quota percentage.")?;
        ensure!(
            p.is_finite() && (0.0..=100.0).contains(&p),
            "Invalid quota percentage."
        );
        return Ok(Some((normalize_zero(p), true)));
    }
    if let Some(raw) = v.get(coarse_key).filter(|val| !val.is_null()) {
        let p = raw.as_f64().context("Invalid quota percentage.")?;
        ensure!(
            p.is_finite() && (0.0..=100.0).contains(&p),
            "Invalid quota percentage."
        );
        return Ok(Some((normalize_zero(p), false)));
    }
    Ok(None)
}

fn upsert_claude_window(
    windows: &mut Vec<QuotaWindow>,
    is_precise: &mut Vec<bool>,
    key: String,
    name: String,
    used: f64,
    precise: bool,
    reset_ms: Option<i64>,
) -> Result<()> {
    ensure!(
        used.is_finite() && (0.0..=100.0).contains(&used),
        "Invalid quota percentage."
    );
    if let Some(idx) = windows.iter().position(|w| w.key == key || w.label == name) {
        if precise && !is_precise[idx] {
            windows[idx].used_pct = used;
            is_precise[idx] = true;
        }
        if windows[idx].resets_at_ms.is_none() && reset_ms.is_some() {
            windows[idx].resets_at_ms = reset_ms;
        }
        return Ok(());
    }
    push(windows, key, name, used, reset_ms)?;
    is_precise.push(precise);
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
    let mut is_precise: Vec<bool> = Vec::new();
    for (field, key, name) in [
        ("five_hour", "five-hour", "5-hour · All models"),
        ("five_hour_all", "five-hour", "5-hour · All models"),
        ("session", "five-hour", "5-hour · All models"),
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
            let (used, precise) = claude_pct(v, "utilization_precise", "utilization")?
                .context("Invalid Claude quota.")?;
            upsert_claude_window(
                &mut probe.windows,
                &mut is_precise,
                key.into(),
                name.into(),
                used,
                precise,
                parse_timestamp_ms(&v["resets_at"]),
            )?;
        }
    }
    let mut next_scoped_idx: usize = 0;
    for (i, v) in limits["model_scoped"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let name = label(v["display_name"].as_str().context("Missing model name.")?)?;
        let (used, precise) =
            claude_pct(v, "utilization_precise", "utilization")?.context("Invalid model quota.")?;
        upsert_claude_window(
            &mut probe.windows,
            &mut is_precise,
            format!("weekly-model-{i}"),
            format!("Weekly · {name}"),
            used,
            precise,
            parse_timestamp_ms(&v["resets_at"]),
        )?;
        next_scoped_idx = i + 1;
    }
    let mut next_five_hour_scoped_idx: usize = 0;
    for row in limits["limits"].as_array().into_iter().flatten() {
        let Some(kind) = row["kind"].as_str() else {
            continue;
        };
        let group = row["group"].as_str().unwrap_or("");
        let (key, name) = match kind {
            "five_hour" | "five_hour_all" | "five_hour_window" | "session" => {
                ("five-hour".to_string(), "5-hour · All models".to_string())
            }
            "five_hour_scoped" => {
                let model = label(
                    row["scope"]["model"]["display_name"]
                        .as_str()
                        .or_else(|| row["display_name"].as_str())
                        .context("Missing model name.")?,
                )?;
                let lbl = format!("5-hour · {model}");
                let key =
                    if let Some(existing) = probe.windows.iter().find(|w| w.label == lbl) {
                        existing.key.clone()
                    } else {
                        while probe.windows.iter().any(|w| {
                            w.key == format!("five-hour-model-{next_five_hour_scoped_idx}")
                        }) {
                            next_five_hour_scoped_idx += 1;
                        }
                        let k = format!("five-hour-model-{next_five_hour_scoped_idx}");
                        next_five_hour_scoped_idx += 1;
                        k
                    };
                (key, lbl)
            }
            "weekly_all" => ("weekly".to_string(), "Weekly · All models".to_string()),
            "weekly_scoped" => {
                let model = label(
                    row["scope"]["model"]["display_name"]
                        .as_str()
                        .or_else(|| row["display_name"].as_str())
                        .context("Missing model name.")?,
                )?;
                let lbl = format!("Weekly · {model}");
                let key = if let Some(existing) = probe.windows.iter().find(|w| w.label == lbl) {
                    existing.key.clone()
                } else {
                    while probe
                        .windows
                        .iter()
                        .any(|w| w.key == format!("weekly-model-{next_scoped_idx}"))
                    {
                        next_scoped_idx += 1;
                    }
                    let k = format!("weekly-model-{next_scoped_idx}");
                    next_scoped_idx += 1;
                    k
                };
                (key, lbl)
            }
            _ if matches!(group, "five_hour" | "session") => {
                if let Some(model_raw) = row["scope"]["model"]["display_name"]
                    .as_str()
                    .or_else(|| row["display_name"].as_str())
                {
                    let model = label(model_raw)?;
                    let lbl = format!("5-hour · {model}");
                    let key = if let Some(existing) = probe.windows.iter().find(|w| w.label == lbl)
                    {
                        existing.key.clone()
                    } else {
                        while probe.windows.iter().any(|w| {
                            w.key == format!("five-hour-model-{next_five_hour_scoped_idx}")
                        }) {
                            next_five_hour_scoped_idx += 1;
                        }
                        let k = format!("five-hour-model-{next_five_hour_scoped_idx}");
                        next_five_hour_scoped_idx += 1;
                        k
                    };
                    (key, lbl)
                } else {
                    ("five-hour".to_string(), "5-hour · All models".to_string())
                }
            }
            _ => continue,
        };
        let (used, precise) = match claude_pct(row, "percent_precise", "percent")? {
            Some(pair) => pair,
            None => claude_pct(row, "utilization_precise", "utilization")?
                .context("Invalid Claude quota.")?,
        };
        upsert_claude_window(
            &mut probe.windows,
            &mut is_precise,
            key,
            name,
            used,
            precise,
            parse_timestamp_ms(&row["resets_at"]),
        )?;
    }
    ensure!(!probe.windows.is_empty(), "Claude did not report windows.");
    let now_ms = crate::now_ms();
    probe.reset_credits = parse_claude_cedar_ember(limits, now_ms)
        .or_else(|| parse_claude_cedar_ember(value, now_ms))
        .or_else(|| parse_embedded_reset_credits(limits, now_ms))
        .or_else(|| parse_embedded_reset_credits(value, now_ms));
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
        let utilization_pct = claude_pct(extra, "utilization_precise", "utilization")
            .ok()
            .flatten()
            .map(|(v, _)| v);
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
            low.contains("gemini") && low.contains("weekly") && w.used_pct >= 95.0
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
        unconfirmed: false,
        observed_at_ms: None,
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

async fn canonicalize_async(path: PathBuf) -> std::io::Result<PathBuf> {
    tokio::task::spawn_blocking(move || path.canonicalize())
        .await
        .map_err(std::io::Error::other)?
}

async fn probe_http_checked(
    provider: Provider,
    config: &Path,
    expected_root: Option<&Path>,
    native: bool,
    access: KeychainAccess,
) -> Result<(Probe, &'static str)> {
    let _permit = PROBES.acquire().await?;
    let concrete = canonicalize_async(config.to_path_buf()).await?;
    if let Some(expected) = expected_root {
        ensure!(
            concrete == expected,
            "Account alias changed before quota read."
        );
    }
    let res = http::probe(provider, &concrete, native, access).await;
    ensure!(
        canonicalize_async(config.to_path_buf()).await? == concrete,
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

async fn probe_native_checked(
    config: &Path,
    expected_root: &Path,
    native: bool,
) -> Result<(Probe, &'static str)> {
    // Always take the narrower native limit first; queued children cannot hold HTTP permits.
    let _native = NATIVE_PROBES.acquire().await?;
    let _probe = PROBES.acquire().await?;
    ensure!(
        canonicalize_async(config.to_path_buf()).await? == expected_root,
        "Account alias changed before native quota read."
    );
    let result = native_claude::probe(expected_root, native).await;
    ensure!(
        canonicalize_async(config.to_path_buf()).await? == expected_root,
        "Account alias changed during native quota read."
    );
    result.map(|p| (p, SOURCE_NATIVE_CLAUDE))
}

async fn refresh_antigravity_session_checked(config: &Path, expected_root: &Path) -> Result<()> {
    // Always take the narrower native limit first; queued children cannot hold HTTP permits.
    let _native = NATIVE_PROBES.acquire().await?;
    let _probe = PROBES.acquire().await?;
    ensure!(
        canonicalize_async(config.to_path_buf()).await? == expected_root,
        "Account alias changed before background session refresh."
    );
    let result = native_antigravity::refresh_session(expected_root).await;
    ensure!(
        canonicalize_async(config.to_path_buf()).await? == expected_root,
        "Account alias changed during background session refresh."
    );
    result
}

fn native_fallback_eligible(provider: Provider, error: &anyhow::Error) -> bool {
    provider == Provider::Claude
        && matches!(
            error.downcast_ref::<http::CredentialAccessError>(),
            Some(
                http::CredentialAccessError::KeychainLocked(_)
                    | http::CredentialAccessError::TokenUnauthorized { .. }
                    | http::CredentialAccessError::ClaudeAuthNeedsNativeProbe(_)
            )
        )
}

fn auth_file_modified_after(harness: &str, root: &Path, since_ms: i64, now_ms: i64) -> bool {
    let names: &[&str] = match harness {
        "antigravity" => &["antigravity-oauth-token", "jetski-standalone-oauth-token"],
        "claude" => &[".credentials.json", ".claude.json"],
        "codex" | "grok" => &["auth.json"],
        "gemini" => &["oauth_creds.json"],
        "copilot" => &["config.json"],
        _ => return false,
    };
    names.iter().any(|name| {
        std::fs::symlink_metadata(root.join(name))
            .ok()
            .filter(|m| !profiles::is_link(m) && m.is_file())
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|d| i64::try_from(d.as_millis()).ok())
            .is_some_and(|mtime_ms| mtime_ms > since_ms && mtime_ms <= now_ms.saturating_add(5_000))
    })
}

/// Read only the selected concrete account in-process. No subprocess or login/refresh-token mutation.
pub async fn probe(provider: Provider, config: &Path, native: bool) -> Result<Probe> {
    probe_http_checked(provider, config, None, native, KeychainAccess::Silent)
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
    reset_credits: Option<ResetCredits>,
    extra_usage: Option<ExtraUsage>,
    retry_at_ms: i64,
    rate_limit_attempts: u8,
    native_attempted_at_ms: i64,
    session_refresh_attempted_at_ms: i64,
}
impl Cached {
    #[cfg(test)]
    fn update(
        root: PathBuf,
        prior: Option<Self>,
        result: Result<(Probe, &'static str)>,
        now: i64,
    ) -> Self {
        Self::update_with_session_refresh(root, prior, result, now, false)
    }

    fn update_with_session_refresh(
        root: PathBuf,
        prior: Option<Self>,
        result: Result<(Probe, &'static str)>,
        now: i64,
        session_refresh_attempted: bool,
    ) -> Self {
        let prior = prior.filter(|old| old.root == root);
        let session_refresh_attempted_at_ms = if session_refresh_attempted {
            now
        } else {
            prior
                .as_ref()
                .map_or(0, |old| old.session_refresh_attempted_at_ms)
        };
        let native_attempted_at_ms = if result
            .as_ref()
            .is_ok_and(|(_, source)| *source == SOURCE_NATIVE_CLAUDE)
            || result.as_ref().err().is_some_and(|e| {
                e.downcast_ref::<native_claude::NativeQuotaError>()
                    .is_some()
            }) {
            now
        } else {
            prior.as_ref().map_or(0, |old| old.native_attempted_at_ms)
        };
        let rate_limit = result
            .as_ref()
            .err()
            .and_then(|e| e.downcast_ref::<http::RateLimited>());
        let rate_limit_attempts = if rate_limit.is_some() {
            prior
                .as_ref()
                .map_or(1, |old| old.rate_limit_attempts.saturating_add(1).min(8))
        } else {
            0
        };
        let retry_at_ms = rate_limit.map_or(0, |limited| {
            let backoff = (60_000_i64 << rate_limit_attempts.saturating_sub(1)).min(900_000);
            now.saturating_add(limited.retry_after_ms.unwrap_or(0).max(backoff))
        });
        let error = if retry_at_ms > 0 {
            let at = chrono::DateTime::from_timestamp_millis(retry_at_ms)
                .map(|at| {
                    at.with_timezone(&chrono::Local)
                        .format("%b %-d, %-I:%M:%S %p %Z")
                        .to_string()
                })
                .unwrap_or_else(|| "the provider cooldown".into());
            Some(format!(
                "Provider temporarily limited quota checks (HTTP 429). Next automatic check after {at}."
            ))
        } else {
            result.as_ref().err().map(sanitize_error)
        };
        let (limits, plan, confirmed, source, reset_credits, extra_usage) = match result {
            Ok((probe, src)) => (
                probe
                    .windows
                    .into_iter()
                    .map(|w| crate::usage::Limit {
                        label: w.label,
                        used_pct: w.used_pct,
                        reset_at: w.resets_at_ms,
                        observed_at: if probe.unconfirmed {
                            probe
                                .observed_at_ms
                                .filter(|at| *at > 0 && *at <= now)
                                .unwrap_or(0)
                        } else {
                            now
                        },
                        local_budget: false,
                        unconfirmed: probe.unconfirmed,
                    })
                    .collect(),
                probe.plan,
                !probe.unconfirmed,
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
        Self {
            root,
            checked: Some(Instant::now()),
            checked_at_ms,
            limits,
            plan,
            confirmed,
            error,
            source,
            reset_credits,
            extra_usage,
            retry_at_ms,
            rate_limit_attempts,
            native_attempted_at_ms,
            session_refresh_attempted_at_ms,
        }
    }

    /// Construct a display-only local `.claude.json` projection without treating it as an executed
    /// probe (`checked = None`, `native_attempted_at_ms = 0`, `checked_at_ms = observed`), preserving
    /// `Cached::from_persisted` invariants and leaving `NATIVE_RETRY_SECS` unarmed.
    fn from_local_native_projection(root: PathBuf, probe: Probe, observed: i64) -> Self {
        let limits = probe
            .windows
            .into_iter()
            .map(|w| crate::usage::Limit {
                label: w.label,
                used_pct: w.used_pct,
                reset_at: w.resets_at_ms,
                observed_at: observed,
                local_budget: false,
                unconfirmed: true,
            })
            .collect();
        Self {
            root,
            checked: None,
            checked_at_ms: observed,
            limits,
            plan: probe.plan,
            confirmed: false,
            error: None,
            source: SOURCE_NATIVE_CLAUDE,
            reset_credits: probe.reset_credits,
            extra_usage: probe.extra_usage,
            retry_at_ms: 0,
            rate_limit_attempts: 0,
            native_attempted_at_ms: 0,
            session_refresh_attempted_at_ms: 0,
        }
    }

    fn from_persisted(p: PersistedQuota) -> Option<Self> {
        if p.checked_at_ms <= 0
            || p.cli_attempted_at_ms < 0
            || p.cli_attempted_at_ms > p.checked_at_ms
            || !p.root.is_absolute()
            || (p.confirmed && p.limits.is_empty())
            || p.limits.len() > 16
            || p.rate_limit_attempts > 8
            || p.native_attempted_at_ms < 0
            || p.native_attempted_at_ms > p.checked_at_ms
            || p.session_refresh_attempted_at_ms < 0
            || p.session_refresh_attempted_at_ms > p.checked_at_ms
            || p.retry_at_ms < 0
            || (p.retry_at_ms > 0
                && (p.confirmed
                    || p.rate_limit_attempts == 0
                    || p.retry_at_ms < p.checked_at_ms
                    || p.retry_at_ms.saturating_sub(p.checked_at_ms) > MAX_RETRY_DELAY_MS))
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
            Some(s) if s == SOURCE_ANTIGRAVITY => SOURCE_ANTIGRAVITY,
            Some(s) if s == SOURCE => SOURCE,
            Some(s) if s == SOURCE_NATIVE_CLAUDE => SOURCE_NATIVE_CLAUDE,
            None => SOURCE,
            Some(_) => return None,
        };
        let limits_valid = p.limits.iter().all(|l| {
            !l.local_budget
                && (p.confirmed != l.unconfirmed)
                && l.used_pct.is_finite()
                && (0.0..=100.0).contains(&l.used_pct)
                && (l.observed_at > 0
                    || (l.observed_at == 0 && l.unconfirmed && source == SOURCE_NATIVE_CLAUDE))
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
            reset_credits: p.reset_credits,
            extra_usage: p.extra_usage,
            retry_at_ms: p.retry_at_ms,
            rate_limit_attempts: p.rate_limit_attempts,
            native_attempted_at_ms: p.native_attempted_at_ms,
            session_refresh_attempted_at_ms: p.session_refresh_attempted_at_ms,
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
            cli_attempted_at_ms: 0,
            reset_credits: self.reset_credits.clone(),
            extra_usage: self.extra_usage.clone(),
            retry_at_ms: self.retry_at_ms,
            rate_limit_attempts: self.rate_limit_attempts,
            native_attempted_at_ms: self.native_attempted_at_ms,
            session_refresh_attempted_at_ms: self.session_refresh_attempted_at_ms,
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

fn native_subdir(harness: &str) -> Option<&'static str> {
    match harness {
        "codex" => Some(".codex"),
        "claude" => Some(".claude"),
        "antigravity" => Some(".gemini/antigravity-cli"),
        "gemini" => Some(".gemini"),
        "grok" => Some(".grok"),
        "copilot" => Some(".copilot"),
        _ => None,
    }
}

fn is_native_account_root(
    is_private: bool,
    account_id: &str,
    harness: &str,
    home_canon: &Path,
    canonical_root: &Path,
) -> bool {
    !is_private
        && (account_id == "local" || account_id == format!("{harness}-local"))
        && native_subdir(harness).is_some_and(|rel| canonical_root == home_canon.join(rel))
}

fn allowed_root(
    home_canon: &Path,
    store_profiles_canon: Option<&Path>,
    harness: &str,
    canonical_root: &Path,
) -> bool {
    let Some(relative) = native_subdir(harness) else {
        return false;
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

/// Validate a selected UI account before opening its native client for authentication.
pub fn native_claude_target(
    account: &crate::crew::Account,
    store_root: Option<&Path>,
) -> Result<(PathBuf, bool)> {
    ensure!(
        account.harness == "claude",
        "This action requires a Claude account."
    );
    let home = directories_next::BaseDirs::new().context("Home directory unavailable.")?;
    let home = home.home_dir().canonicalize()?;
    let root = account.root.canonicalize()?;
    let store_profiles = store_root
        .map(|r| r.join("profiles"))
        .and_then(|p| p.canonicalize().ok());
    ensure!(
        allowed_root(&home, store_profiles.as_deref(), "claude", &root),
        "Claude account path is outside its profile storage."
    );
    let native = store_root.is_none() && (account.id == "local" || account.id == "claude-local");
    if native {
        ensure!(
            root == home.join(".claude"),
            "Native Claude profile changed."
        );
    }
    Ok((root, native))
}

pub fn needs_native_claude(status: &str) -> bool {
    status.contains("Native Claude quota check failed:")
        || status.starts_with("stale · Native Claude quota;")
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
    /// Targeted on-demand verification for standby backups of one provider (used when
    /// the active account hits its threshold and standby capacity must be freshly verified).
    ProviderStandby(&'a str),
}

#[derive(Clone, Copy)]
pub struct RefreshOptions<'a> {
    pub store_root: Option<&'a Path>,
    pub force: bool,
    pub only_key: Option<&'a str>,
    /// Explicit desktop consent only. Ignored unless force + only_key select this one account.
    pub authorize_keychain: bool,
    /// Desktop quota-only Claude recovery; offline captures and generic probes stay in-process.
    pub allow_native_fallback: bool,
    /// Opt-in silent background keep-alive for short-lived 60m provider sessions (e.g. Antigravity).
    /// Offline captures, `--demo`, and generic probes keep this strictly false.
    pub auto_refresh_sessions: bool,
    pub filter: RefreshFilter<'a>,
    pub standby_quota_secs: u64,
    pub active_defaults: Option<&'a crate::shim::ActiveDefaults>,
}

impl Default for RefreshOptions<'_> {
    fn default() -> Self {
        Self {
            store_root: None,
            force: false,
            only_key: None,
            authorize_keychain: false,
            allow_native_fallback: false,
            auto_refresh_sessions: false,
            filter: RefreshFilter::All,
            standby_quota_secs: INACTIVE_QUOTA_SECS,
            active_defaults: None,
        }
    }
}

impl RefreshOptions<'_> {
    fn keychain_access(&self, key: &str) -> KeychainAccess {
        if cfg!(target_os = "macos")
            && self.authorize_keychain
            && self.force
            && self.only_key == Some(key)
        {
            KeychainAccess::UserInitiated
        } else {
            KeychainAccess::Silent
        }
    }
}

#[derive(Default)]
pub struct Collector {
    cache: BTreeMap<String, Cached>,
}
impl Collector {
    /// Direct probe result, independent of separately observed limits retained in the UI.
    pub fn account_result(
        &self,
        is_private: bool,
        account: &crate::crew::Account,
    ) -> Result<(), String> {
        if !account.root.is_dir() {
            return Err(
                "Profile folder does not exist on disk. Click Launch CLI to recreate and sign in."
                    .to_string(),
            );
        }
        let cached = self
            .cache
            .get(&cache_key(is_private, &account.key))
            .filter(|c| account.root.canonicalize().is_ok_and(|root| root == c.root))
            .ok_or_else(|| "No quota result is available for this account.".to_string())?;
        if cached.confirmed && !cached.limits.is_empty() {
            Ok(())
        } else {
            Err(cached
                .error
                .clone()
                .unwrap_or_else(|| "Provider quota is unavailable.".into()))
        }
    }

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
        let is_private = opts.store_root.is_some();
        let effective_filter = match opts.only_key {
            Some(key) => RefreshFilter::OnlyKey(key),
            None => opts.filter,
        };

        // Pre-probe filesystem inspection runs in a single blocking batch so Tokio async workers
        // never execute synchronous `canonicalize()` or `symlink_metadata()` calls.
        let home_owned = home.to_path_buf();
        let store_profiles_owned = opts.store_root.map(|r| r.join("profiles"));
        let auto_refresh_sessions = opts.auto_refresh_sessions;
        let pre_inputs: Vec<(String, String, PathBuf, Option<i64>)> = snapshot
            .accounts
            .iter()
            .take(200)
            .map(|account| {
                let ckey = cache_key(is_private, &account.key);
                let reauth_since = self.cache.get(&ckey).and_then(|cached| {
                    cached
                        .error
                        .as_deref()
                        .is_some_and(needs_reauth)
                        .then_some(cached.checked_at_ms)
                });
                (
                    account.id.clone(),
                    account.harness.clone(),
                    account.root.clone(),
                    reauth_since,
                )
            })
            .collect();
        let Ok((home_canon, store_profiles_canon, native_tools_canon, pre_fs)) =
            tokio::task::spawn_blocking(move || {
                let home_c = home_owned.canonicalize().unwrap_or(home_owned);
                let store_c = store_profiles_owned.and_then(|p| p.canonicalize().ok());
                let mut native_c: BTreeMap<&'static str, PathBuf> = BTreeMap::new();
                for h in [
                    "claude",
                    "codex",
                    "antigravity",
                    "grok",
                    "gemini",
                    "copilot",
                ] {
                    if let Some(rel) = native_subdir(h)
                        && let Ok(c) = home_c.join(rel).canonicalize()
                    {
                        native_c.insert(h, c);
                    }
                }
                let fs_info: Vec<(Option<PathBuf>, bool, bool)> = pre_inputs
                    .into_iter()
                    .map(|(id, harness, root_path, reauth_since)| {
                        let canon = root_path.canonicalize().ok();
                        let modified = match (&canon, reauth_since) {
                            (Some(r), Some(since)) => {
                                auth_file_modified_after(&harness, r, since, now)
                            }
                            _ => false,
                        };
                        let agy_expiring_soon = if auto_refresh_sessions
                            && harness == "antigravity"
                            && let Some(r) = canon.as_deref()
                            && allowed_root(&home_c, store_c.as_deref(), "antigravity", r)
                        {
                            let native =
                                is_native_account_root(is_private, &id, "antigravity", &home_c, r);
                            http::inspect_credential_metadata(Provider::Antigravity, r, native)
                                .is_some_and(|m| {
                                    m.has_refresh_token
                                        && m.expires_at_ms.is_some_and(|exp| {
                                            exp <= now.saturating_add(
                                                native_antigravity::SESSION_REFRESH_LEAD_MS,
                                            )
                                        })
                                })
                        } else {
                            false
                        };
                        (canon, modified, agy_expiring_soon)
                    })
                    .collect();
                (home_c, store_c, native_c, fs_info)
            })
            .await
        else {
            return false;
        };

        let mut http_jobs = tokio::task::JoinSet::new();
        for (account, (canon_opt, auth_modified, agy_expiring_soon)) in
            snapshot.accounts.iter().take(200).zip(pre_fs)
        {
            let ckey = cache_key(is_private, &account.key);
            let native_tool_canon = native_tools_canon
                .get(account.harness.as_str())
                .map(PathBuf::as_path);
            let is_default = is_system_default_account(account, is_private, opts.active_defaults)
                || is_implicit_native_default_account_with_canon(
                    account,
                    is_private,
                    &home_canon,
                    canon_opt.as_deref(),
                    native_tool_canon,
                    opts.active_defaults,
                );
            match effective_filter {
                RefreshFilter::All => {}
                RefreshFilter::OnlyKey(target) => {
                    if account.key != target {
                        continue;
                    }
                }
                RefreshFilter::StandbyOrUnconfirmed => {
                    let active = is_active_account(account, now) || is_default;
                    let needs_check = !active
                        || self.cache.get(&ckey).is_none_or(|c| {
                            !c.confirmed || c.limits.is_empty() || has_elapsed_reset(&c.limits, now)
                        });
                    if !needs_check {
                        continue;
                    }
                }
                RefreshFilter::ProviderStandby(harness_filter) => {
                    if !account.harness.eq_ignore_ascii_case(harness_filter) || is_default {
                        continue;
                    }
                }
            }
            let harness = account.harness.as_str();
            let Some(root) = canon_opt else {
                continue;
            };
            if !allowed_root(&home_canon, store_profiles_canon.as_deref(), harness, &root) {
                continue;
            }
            let base_interval = settings.get(harness).quota_secs;
            let interval = if is_default {
                base_interval
            } else {
                interval_secs_with_standby(account, settings, opts.standby_quota_secs, now)
            };
            let session_refresh_cooldown_ms =
                (native_antigravity::SESSION_REFRESH_RETRY_SECS * 1_000) as i64;
            let prior_session_refresh_at = self
                .cache
                .get(&ckey)
                .filter(|c| c.root == root)
                .map_or(0, |c| c.session_refresh_attempted_at_ms);
            let can_attempt_session_refresh = opts.auto_refresh_sessions
                && (opts.force
                    || prior_session_refresh_at == 0
                    || now.saturating_sub(prior_session_refresh_at) >= session_refresh_cooldown_ms);
            if self.cache.get(&ckey).is_some_and(|cached| {
                if cached.root != root {
                    return false;
                }
                // Provider cooldowns also apply to screen entry and manual Refresh.
                if cached.retry_at_ms > now {
                    return true;
                }
                if opts.force {
                    return false;
                }
                // Proactively wake up expiring-soon or expired Antigravity sessions ~5 min
                // before the 60m access token expires when opt-in keep-alive is enabled.
                if agy_expiring_soon && can_attempt_session_refresh {
                    return false;
                }
                if cached.error.is_some()
                    && cached.native_attempted_at_ms > 0
                    && now.saturating_sub(cached.native_attempted_at_ms)
                        < (NATIVE_RETRY_SECS * 1_000) as i64
                {
                    return true;
                }
                // Trigger an immediate recheck once when a confirmed reset boundary passes,
                // but if we already checked at/after that reset_at, throttle via base_interval.
                let native_reading = cached.source == SOURCE_NATIVE_CLAUDE
                    && cached.error.is_none()
                    && !cached.limits.is_empty();
                let unchecked_elapsed_reset = (cached.confirmed || native_reading)
                    && cached.limits.iter().any(|l| {
                        !l.local_budget
                            && (!l.unconfirmed || native_reading)
                            && l.reset_at
                                .is_some_and(|r| r <= now && cached.checked_at_ms < r)
                    });
                if unchecked_elapsed_reset {
                    return false;
                }
                let is_reauth_error = cached.error.as_deref().is_some_and(needs_reauth);
                if is_reauth_error && auth_modified {
                    return false;
                }
                let deferred_auth_error =
                    is_reauth_error || cached.error.as_deref().is_some_and(needs_keychain_access);
                // Failed probes or lagging elapsed resets use base_interval instead of standby cadence,
                // except locally known expired/reauth errors or locked Keychain which back off to
                // avoid 45s retry hammering (while force=true or a rewritten auth file checks immediately).
                let effective = if (cached.confirmed
                    || (native_reading && cached.limits.iter().all(|l| l.observed_at > 0)))
                    && !has_elapsed_reset(&cached.limits, now)
                {
                    interval
                } else if deferred_auth_error {
                    base_interval.max(REFRESH_PENDING_RETRY_SECS)
                } else {
                    base_interval
                };
                cached.within_interval(effective, now)
            }) {
                continue;
            }
            let native =
                is_native_account_root(is_private, &account.id, harness, &home_canon, &root);
            let requested = account.root.clone();
            let access = opts.keychain_access(&account.key);
            let harness = harness.to_string();
            let allow_native_fallback = opts.allow_native_fallback;
            http_jobs.spawn(async move {
                let mut session_refresh_attempted = false;
                let result = if let Ok(provider) = harness.parse::<Provider>() {
                    if provider == Provider::Antigravity
                        && agy_expiring_soon
                        && can_attempt_session_refresh
                    {
                        session_refresh_attempted = true;
                        let _ = refresh_antigravity_session_checked(&requested, &root).await;
                        probe_http_checked(provider, &requested, Some(&root), native, access).await
                    } else {
                        let direct =
                            probe_http_checked(provider, &requested, Some(&root), native, access)
                                .await;
                        match direct {
                            Err(error)
                                if provider == Provider::Antigravity
                                    && can_attempt_session_refresh
                                    && matches!(
                                        error.downcast_ref::<http::CredentialAccessError>(),
                                        Some(
                                            http::CredentialAccessError::AntigravityTokenRefreshPending
                                        )
                                    ) =>
                            {
                                session_refresh_attempted = true;
                                match refresh_antigravity_session_checked(&requested, &root).await {
                                    Ok(()) => {
                                        probe_http_checked(
                                            provider,
                                            &requested,
                                            Some(&root),
                                            native,
                                            access,
                                        )
                                        .await
                                    }
                                    Err(_) => Err(error),
                                }
                            }
                            Err(error)
                                if allow_native_fallback
                                    && native_fallback_eligible(provider, &error) =>
                            {
                                let native_res =
                                    probe_native_checked(&requested, &root, native).await;
                                if auto_refresh_sessions
                                    && provider == Provider::Claude
                                    && native_res.is_ok()
                                {
                                    // If Claude refreshed its own OAuth token during the native check,
                                    // promote immediately to confirmed direct HTTPS quota.
                                    match probe_http_checked(
                                        provider,
                                        &requested,
                                        Some(&root),
                                        native,
                                        access,
                                    )
                                    .await
                                    {
                                        Ok(confirmed) => Ok(confirmed),
                                        Err(_) => native_res,
                                    }
                                } else {
                                    native_res
                                }
                            }
                            result => result,
                        }
                    }
                } else {
                    let res = other::probe(&harness, &root).await.map(|p| (p, SOURCE));
                    if canonicalize_async(requested).await.ok().as_deref() != Some(root.as_path()) {
                        Err(anyhow::anyhow!("Account alias changed during quota read."))
                    } else {
                        res
                    }
                };
                (ckey, root, result, session_refresh_attempted)
            });
        }

        let mut dirty = false;
        while let Some(joined) = http_jobs.join_next().await {
            let Ok((ckey, root, result, session_refresh_attempted)) = joined else {
                continue;
            };
            let prior = self.cache.remove(&ckey);
            self.cache.insert(
                ckey,
                Cached::update_with_session_refresh(
                    root,
                    prior,
                    result,
                    crate::now_ms(),
                    session_refresh_attempted,
                ),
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

        // Post-probe filesystem verification and local `.claude.json` reads also execute inside a
        // single `spawn_blocking` batch, strictly scoped to `effective_filter` so targeted
        // `OnlyKey` / `ProviderStandby` refreshes never read or mutate unrelated accounts.
        let proj_now = crate::now_ms();
        let mut post_inputs: Vec<(usize, String, String, PathBuf, bool)> = Vec::new();
        for (idx, a) in snapshot.accounts.iter().enumerate() {
            match effective_filter {
                RefreshFilter::OnlyKey(target) if a.key != target => continue,
                RefreshFilter::ProviderStandby(harness_filter)
                    if !a.harness.eq_ignore_ascii_case(harness_filter) =>
                {
                    continue;
                }
                _ => {}
            }
            let ckey = cache_key(is_private, &a.key);
            let want_native_claude = opts.allow_native_fallback
                && a.harness == "claude"
                && self.cache.get(&ckey).is_none_or(|c| !c.confirmed);
            post_inputs.push((
                idx,
                a.id.clone(),
                a.harness.clone(),
                a.root.clone(),
                want_native_claude,
            ));
        }

        let home_for_post = home_canon.clone();
        let store_for_post = store_profiles_canon.clone();
        let Ok(post_fs) = tokio::task::spawn_blocking(move || {
            post_inputs
                .into_iter()
                .map(|(idx, id, harness, root_path, want_native_claude)| {
                    let canon = root_path.canonicalize().ok();
                    let is_dir = root_path.is_dir();
                    let allowed = canon.as_deref().is_some_and(|r| {
                        allowed_root(&home_for_post, store_for_post.as_deref(), &harness, r)
                    });
                    let native_cached = if want_native_claude && allowed {
                        let r = canon.as_ref().unwrap();
                        let native_home_claude =
                            is_native_account_root(is_private, &id, "claude", &home_for_post, r);
                        native_claude::cached(r, native_home_claude, proj_now)
                    } else {
                        None
                    };
                    (idx, canon, is_dir, allowed, native_cached)
                })
                .collect::<Vec<_>>()
        })
        .await
        else {
            return dirty;
        };

        for (idx, canon_root, is_dir, allowed, native_cached) in post_fs {
            let a = &mut snapshot.accounts[idx];
            let native_tool_canon = native_tools_canon
                .get(a.harness.as_str())
                .map(PathBuf::as_path);
            let is_default = is_system_default_account(a, is_private, opts.active_defaults)
                || is_implicit_native_default_account_with_canon(
                    a,
                    is_private,
                    &home_canon,
                    canon_root.as_deref(),
                    native_tool_canon,
                    opts.active_defaults,
                );
            if matches!(effective_filter, RefreshFilter::ProviderStandby(_)) && is_default {
                continue;
            }
            let ckey = cache_key(is_private, &a.key);
            let matches_native_projection_scope = match effective_filter {
                RefreshFilter::All
                | RefreshFilter::OnlyKey(_)
                | RefreshFilter::ProviderStandby(_) => true,
                RefreshFilter::StandbyOrUnconfirmed => {
                    let active = is_active_account(a, proj_now) || is_default;
                    !active
                        || self.cache.get(&ckey).is_none_or(|c| {
                            !c.confirmed
                                || c.limits.is_empty()
                                || has_elapsed_reset(&c.limits, proj_now)
                        })
                }
            };
            if matches_native_projection_scope
                && opts.allow_native_fallback
                && a.harness == "claude"
                && allowed
                && let Some(root) = canon_root.as_ref()
            {
                if let Some(cached) = self.cache.get_mut(&ckey) {
                    if !cached.confirmed
                        && *root == cached.root
                        && let Some((probe, observed)) = native_cached
                        && observed
                            > cached
                                .limits
                                .iter()
                                .map(|l| l.observed_at)
                                .max()
                                .unwrap_or(0)
                        && (cached.error.is_some()
                            || cached.limits.is_empty()
                            || cached.limits.iter().all(|l| l.observed_at > 0)
                            || observed > cached.checked_at_ms)
                    {
                        let projected = Cached::from_local_native_projection(
                            cached.root.clone(),
                            probe,
                            observed,
                        );
                        cached.limits = projected.limits;
                        if projected.reset_credits.is_some() {
                            cached.reset_credits = projected.reset_credits;
                        }
                        cached.extra_usage = projected.extra_usage;
                        cached.source = SOURCE_NATIVE_CLAUDE;
                        cached.checked_at_ms = cached.checked_at_ms.max(observed);
                        if cached.retry_at_ms > 0 && cached.retry_at_ms < cached.checked_at_ms {
                            cached.retry_at_ms = 0;
                            cached.rate_limit_attempts = 0;
                        }
                        if cached.native_attempted_at_ms > cached.checked_at_ms {
                            cached.native_attempted_at_ms = cached.checked_at_ms;
                        }
                        // Preserve the failure, unexpired retry deadline and attempt counters. This read is local.
                        cached.confirmed = false;
                        dirty = true;
                    }
                } else if let Some((probe, observed)) = native_cached {
                    let entry = Cached::from_local_native_projection(root.clone(), probe, observed);
                    self.cache.insert(ckey.clone(), entry);
                    dirty = true;
                }
            }
            if let Some(cached) = self
                .cache
                .get(&ckey)
                .filter(|c| allowed && canon_root.as_deref() == Some(c.root.as_path()))
            {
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
                if !cached.limits.is_empty() {
                    // Projected Trogdor windows supersede an older source's availability note.
                    a.quota_summary = None;
                }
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
                } else if cached.source == SOURCE_NATIVE_CLAUDE
                    && cached.error.is_none()
                    && !cached.limits.is_empty()
                {
                    if cached.limits.iter().all(|l| l.observed_at > 0) {
                        "stale · Native Claude quota; original observation time retained. Shown as last known.".into()
                    } else {
                        "stale · Native Claude quota; observation time not supplied. Shown as last known.".into()
                    }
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
            } else if !is_dir {
                a.vendor_source = SOURCE.into();
                a.quota_summary = None;
                a.quota_status = "unavailable · Profile folder does not exist on disk. Click Launch CLI to recreate and sign in.".into();
            }
        }
        dirty
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_reset_offsets_missing_dates_and_epoch_sentinels_stay_consistent() {
        for (value, expected) in [
            (json!("2026-12-01T08:00:00Z"), Some(1_796_112_000_000)),
            (json!("2026-12-01T03:00:00-05:00"), Some(1_796_112_000_000)),
            (json!("2026-12-01T04:00:00-04:00"), Some(1_796_112_000_000)),
            (json!("2026-12-01T08:00:00.123Z"), Some(1_796_112_000_123)),
            (json!("1970-01-01T00:00:00Z"), None),
            (json!("2026-12-01T03:00:00"), None),
            (json!("invalid"), None),
            (json!(null), None),
        ] {
            let claude = parse_claude(&json!({"rate_limits_available":true,"rate_limits":{"seven_day":{"utilization":0,"resets_at":value}}})).unwrap();
            let gemini = other::parse_gemini(&json!({"buckets":[{"modelId":"gemini-pro","remainingFraction":1,"resetTime":value}]})).unwrap();
            let copilot = other::parse_copilot(&json!({"quotaSnapshots":{"premium_interactions":{"remainingPercentage":100,"resetDate":value}}})).unwrap();
            let grok = other::parse_grok(&json!({"creditUsagePercent":0,"resetAt":value})).unwrap();
            for (provider, probe) in [
                ("claude", claude),
                ("gemini", gemini),
                ("copilot", copilot),
                ("grok", grok),
            ] {
                assert_eq!(
                    probe.windows[0].resets_at_ms, expected,
                    "{provider}: {value}"
                );
            }
        }
    }

    #[test]
    fn antigravity_estimate_classification_preserves_native_dates_and_persisted_quota_age() {
        let now = crate::now_ms();
        let iso = |at| {
            chrono::DateTime::from_timestamp_millis(at)
                .unwrap()
                .to_rfc3339()
        };
        let raw = format!(
            "Gemini Models\tWeekly Limit Remaining\t100%\t{}\nGemini Models\tFive Hour Limit Remaining\t100%\t{}",
            iso(now + 604_800_000),
            iso(now + 18_000_000)
        );
        let probe = parse_antigravity(&raw).unwrap();
        assert!(probe.windows.iter().all(|w| w.resets_at_ms.is_some()));
        let cached = Cached::update(
            absolute_profile("antigravity"),
            None,
            Ok((probe, SOURCE_ANTIGRAVITY)),
            now,
        );
        let mut collector = Collector::default();
        collector.load_persisted(BTreeMap::from([(
            "antigravity:unused".into(),
            cached.to_persisted(),
        )]));
        let restored = &collector.cache["antigravity:unused"];
        assert!(restored.limits.iter().all(|l| l.reset_at.is_some()
            && l.used_pct == 0.
            && l.observed_at == now
            && reset_is_estimate("antigravity", l)
            && !reset_is_estimate("claude", l)
            && !reset_is_estimate("codex", l)));
        assert!(restored.confirmed);
        assert_eq!(restored.checked_at_ms, now);
    }

    #[test]
    fn native_fallback_is_only_for_claude_auth_failures_and_never_rate_limits_or_bad_profiles() {
        for error in [
            http::CredentialAccessError::TokenUnauthorized { status: 401 },
            http::CredentialAccessError::TokenUnauthorized { status: 403 },
            http::CredentialAccessError::KeychainLocked("locked".into()),
            http::CredentialAccessError::ClaudeAuthNeedsNativeProbe("keychain miss".into()),
        ] {
            let error = anyhow::Error::new(error);
            assert!(native_fallback_eligible(Provider::Claude, &error));
            assert!(!native_fallback_eligible(Provider::Codex, &error));
            assert!(!native_fallback_eligible(Provider::Antigravity, &error));
        }
        for error in [
            anyhow::Error::new(http::RateLimited {
                retry_after_ms: Some(60_000),
            }),
            anyhow::anyhow!("Saved credential is invalid."),
            anyhow::anyhow!("Account alias changed during quota read."),
        ] {
            assert!(!native_fallback_eligible(Provider::Claude, &error));
        }
        assert!(!RefreshOptions::default().allow_native_fallback);
    }

    #[test]
    fn native_quota_without_observation_age_is_last_known_after_restart() {
        let now = crate::now_ms();
        let mut probe = parse_claude(&json!({"rate_limits_available":true,"rate_limits":{"seven_day":{"utilization":100,"resets_at":"2027-01-01T12:00:00Z"}}})).unwrap();
        probe.unconfirmed = true;
        let cached = Cached::update(
            absolute_profile("claude"),
            None,
            Ok((probe, SOURCE_NATIVE_CLAUDE)),
            now,
        );
        assert!(!cached.confirmed);
        assert_eq!(cached.native_attempted_at_ms, now);
        assert_eq!(cached.limits[0].observed_at, 0);
        assert_eq!(cached.limits[0].used_pct, 100.0);
        assert!(!cached.limits[0].fresh(now));
        let restored = Cached::from_persisted(cached.to_persisted()).unwrap();
        assert!(!restored.confirmed && restored.limits[0].unconfirmed);
        let mut invalid = cached.to_persisted();
        invalid.confirmed = true;
        assert!(Cached::from_persisted(invalid).is_none());
    }

    #[tokio::test]
    async fn native_retry_delay_survives_restart_and_reset_boundary_triggers_a_new_read() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().canonicalize().unwrap();
        let root = home.join(".claude-native");
        std::fs::create_dir(&root).unwrap();
        // Any attempted read fails locally: these tests never access live credentials/providers.
        std::fs::write(root.join(".credentials.json"), "invalid").unwrap();
        let now = crate::now_ms();
        let mut probe = parse_claude(
            &json!({"rate_limits_available":true,"rate_limits":{"seven_day":{"utilization":100}}}),
        )
        .unwrap();
        probe.unconfirmed = true;
        let original = Cached::update(root.clone(), None, Ok((probe, SOURCE_NATIVE_CLAUDE)), now);
        let mut failed = Cached::from_persisted(original.to_persisted()).unwrap();
        failed.error = Some("Native Claude quota check failed: Claude sign-in is required.".into());
        let mut snapshot = crate::crew::Snapshot {
            accounts: vec![crate::crew::Account {
                key: "claude:native".into(),
                harness: "claude".into(),
                root,
                ..Default::default()
            }],
            ..Default::default()
        };
        let settings = crate::refresh::Settings::default();
        for force in [false, true] {
            let mut collector = Collector::default();
            collector.load_persisted(BTreeMap::from([(
                "claude:native".into(),
                failed.to_persisted(),
            )]));
            let changed = collector
                .refresh_with_options(
                    &mut snapshot,
                    &home,
                    &settings,
                    RefreshOptions {
                        force,
                        ..Default::default()
                    },
                )
                .await;
            assert_eq!(changed, force);
            assert_eq!(
                needs_native_claude(&snapshot.accounts[0].quota_status),
                !force
            );
            assert!(!snapshot.accounts[0].limits[0].fresh(crate::now_ms()));
        }
        let mut reset = original;
        reset.checked_at_ms = now - 2_000;
        reset.native_attempted_at_ms = now - 2_000;
        reset.limits[0].reset_at = Some(now - 1_000);
        let mut collector = Collector::default();
        collector.load_persisted(BTreeMap::from([(
            "claude:native".into(),
            reset.to_persisted(),
        )]));
        assert!(
            collector
                .refresh_with_options(&mut snapshot, &home, &settings, RefreshOptions::default())
                .await
        );
        assert!(snapshot.accounts[0].quota_checked_at >= now);
    }

    #[tokio::test]
    async fn newer_native_snapshot_replaces_existing_last_known_without_renewing_age_or_cooldown() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let root = home.join(".claude-fyc");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join(".credentials.json"), "invalid").unwrap();
        let now = crate::now_ms();
        let mut probe = parse_claude(
            &json!({"rate_limits_available":true,"rate_limits":{"seven_day":{"utilization":0}}}),
        )
        .unwrap();
        probe.unconfirmed = true;
        probe.observed_at_ms = Some(now - 10_000);
        let mut cached = Cached::update(root.clone(), None, Ok((probe, SOURCE_NATIVE_CLAUDE)), now);
        cached.retry_at_ms = now + 60_000;
        cached.rate_limit_attempts = 2;
        let mut collector = Collector::default();
        collector.cache.insert("claude:fyc".into(), cached);
        let mut snapshot = crate::crew::Snapshot {
            accounts: vec![crate::crew::Account {
                key: "claude:fyc".into(),
                harness: "claude".into(),
                root: root.clone(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let settings = crate::refresh::Settings::default();
        let options = RefreshOptions {
            allow_native_fallback: true,
            ..Default::default()
        };
        for (observed, used, expected, changed) in [
            (now - 5_000, 82., 82., true),
            (now - 8_000, 10., 82., false),
        ] {
            let local = json!({"oauthAccount":{"accountUuid":"fyc"},"cachedUsageUtilization":{"accountUuid":"fyc","fetchedAtMs":observed,"utilization":{"seven_day":{"utilization":used}}}});
            std::fs::write(root.join(".claude.json"), local.to_string()).unwrap();
            assert_eq!(
                collector
                    .refresh_with_options(&mut snapshot, &home, &settings, options)
                    .await,
                changed
            );
            let cached = &collector.cache["claude:fyc"];
            assert_eq!(cached.limits[0].used_pct, expected);
            assert_eq!(cached.limits[0].observed_at, now - 5_000);
            assert_eq!(cached.retry_at_ms, now + 60_000);
            assert_eq!(cached.rate_limit_attempts, 2);
            assert!(!cached.confirmed && !cached.limits[0].fresh(now));
        }
        // An older disk snapshot cannot overwrite a newer response whose age was omitted.
        let cached = collector.cache.get_mut("claude:fyc").unwrap();
        cached.limits[0].observed_at = 0;
        cached.limits[0].used_pct = 100.;
        assert!(
            !collector
                .refresh_with_options(&mut snapshot, &home, &settings, options)
                .await
        );
        assert_eq!(collector.cache["claude:fyc"].limits[0].used_pct, 100.);
    }

    #[tokio::test]
    async fn native_local_snapshot_populates_empty_quota_without_bypassing_provider_cooldown() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let root = home.join(".claude-iquint");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join(".credentials.json"), "invalid").unwrap();
        let now = crate::now_ms();
        let observed = now - 1_000;
        let local = json!({"oauthAccount":{"accountUuid":"iquint"},"cachedUsageUtilization":{"accountUuid":"iquint","fetchedAtMs":observed,"utilization":{"seven_day":{"utilization":82}}}});
        std::fs::write(root.join(".claude.json"), local.to_string()).unwrap();
        let limited = Cached::update(
            root.clone(),
            None,
            Err(http::RateLimited {
                retry_after_ms: Some(3_600_000),
            }
            .into()),
            now - 2_000,
        );
        let retry_at = limited.retry_at_ms;
        let mut collector = Collector::default();
        collector.cache.insert("claude:iquint".into(), limited);
        let mut snapshot = crate::crew::Snapshot {
            accounts: vec![crate::crew::Account {
                key: "claude:iquint".into(),
                harness: "claude".into(),
                root,
                quota_summary: Some("Old source reported no quota".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let settings = crate::refresh::Settings::default();
        let options = RefreshOptions {
            force: true,
            allow_native_fallback: true,
            ..Default::default()
        };
        assert!(
            collector
                .refresh_with_options(&mut snapshot, &home, &settings, options)
                .await
        );
        let cached = &collector.cache["claude:iquint"];
        assert_eq!(cached.retry_at_ms, retry_at);
        assert_eq!(cached.rate_limit_attempts, 1);
        assert_eq!(cached.native_attempted_at_ms, 0);
        assert_eq!(cached.limits[0].observed_at, observed);
        assert_eq!(cached.limits[0].used_pct, 82.);
        assert!(!cached.limits[0].fresh(now));
        assert!(Cached::from_persisted(cached.to_persisted()).is_some());
        assert!(is_rate_limited(&snapshot.accounts[0].quota_status));
        assert!(snapshot.accounts[0].quota_summary.is_none());
        assert!(
            !collector
                .refresh_with_options(&mut snapshot, &home, &settings, options)
                .await
        );
    }

    #[tokio::test]
    async fn rate_limit_cooldown_survives_restart_and_forced_refresh_but_not_root_change() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().canonicalize().unwrap();
        let root = home.join(".claude-fyc");
        std::fs::create_dir(&root).unwrap();
        // Invalid fixture prevents any Keychain/network read if a probe runs.
        std::fs::write(root.join(".credentials.json"), "invalid").unwrap();
        let now = crate::now_ms();
        let probe = parse_claude(
            &json!({"rate_limits_available":true,"rate_limits":{"seven_day":{"utilization":100}}}),
        )
        .unwrap();
        let old = Cached::update(root.clone(), None, Ok((probe, SOURCE)), now - 5_000);
        let limited = Cached::update(
            root.clone(),
            Some(old),
            Err(http::RateLimited {
                retry_after_ms: Some(180_000),
            }
            .into()),
            now,
        );
        assert_eq!(limited.retry_at_ms, now + 180_000);
        assert!(limited.limits[0].unconfirmed);
        assert_eq!(limited.limits[0].observed_at, now - 5_000);
        let mut collector = Collector::default();
        let persisted =
            serde_json::from_str(&serde_json::to_string(&limited.to_persisted()).unwrap()).unwrap();
        collector.load_persisted(BTreeMap::from([("claude:fyc".into(), persisted)]));
        let mut snapshot = crate::crew::Snapshot {
            accounts: vec![crate::crew::Account {
                key: "claude:fyc".into(),
                harness: "claude".into(),
                root: root.clone(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let settings = crate::refresh::Settings::default();
        let opts = RefreshOptions {
            force: true,
            only_key: Some("claude:fyc"),
            ..Default::default()
        };
        assert!(
            !collector
                .refresh_with_options(&mut snapshot, &home, &settings, opts)
                .await
        );
        assert_eq!(snapshot.accounts[0].quota_checked_at, now);
        assert!(is_rate_limited(&snapshot.accounts[0].quota_status));
        assert!(
            snapshot.accounts[0]
                .quota_status
                .contains("Next automatic check")
        );
        assert!(!snapshot.accounts[0].limits[0].fresh(now));
        // The retry becomes eligible when the server cooldown has elapsed.
        collector.cache.get_mut("claude:fyc").unwrap().retry_at_ms = now - 1;
        assert!(
            collector
                .refresh_with_options(&mut snapshot, &home, &settings, opts)
                .await
        );
        assert!(!is_rate_limited(&snapshot.accounts[0].quota_status));
        assert_eq!(collector.cache["claude:fyc"].retry_at_ms, 0);
        collector.cache.insert("claude:fyc".into(), limited);
        let replacement = home.join(".claude-iquint");
        std::fs::create_dir(&replacement).unwrap();
        std::fs::write(replacement.join(".credentials.json"), "invalid").unwrap();
        snapshot.accounts[0].root = replacement;
        assert!(
            collector
                .refresh_with_options(&mut snapshot, &home, &settings, opts)
                .await
        );
        assert!(snapshot.accounts[0].limits.is_empty());
        assert_eq!(collector.cache["claude:fyc"].retry_at_ms, 0);
    }

    #[test]
    fn missing_retry_after_backs_off_and_recovery_resets_retry_state() {
        let now = crate::now_ms();
        let root = absolute_profile("claude");
        let mut prior = None;
        for seconds in [60, 120, 240, 480, 900, 900, 900, 900, 900] {
            let failed = Cached::update(
                root.clone(),
                prior,
                Err(http::RateLimited {
                    retry_after_ms: None,
                }
                .into()),
                now,
            );
            assert_eq!(failed.retry_at_ms, now + seconds * 1_000);
            assert!(
                failed
                    .error
                    .as_ref()
                    .unwrap()
                    .contains("Next automatic check")
            );
            prior = Cached::from_persisted(failed.to_persisted());
            assert!(prior.is_some());
        }
        let mut corrupt = prior.as_ref().unwrap().to_persisted();
        corrupt.retry_at_ms = now + MAX_RETRY_DELAY_MS + 1;
        assert!(Cached::from_persisted(corrupt).is_none());
        let probe = parse_claude(
            &json!({"rate_limits_available":true,"rate_limits":{"seven_day":{"utilization":20}}}),
        )
        .unwrap();
        let recovered = Cached::update(root, prior, Ok((probe, SOURCE)), now);
        assert!(recovered.confirmed);
        assert_eq!(recovered.rate_limit_attempts, 0);
        assert_eq!(recovered.retry_at_ms, 0);
        assert!(recovered.error.is_none());
    }

    fn absolute_profile(name: &str) -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(format!(r"C:\profiles\{name}"))
        } else {
            PathBuf::from(format!("/profiles/{name}"))
        }
    }

    #[test]
    fn keychain_consent_requires_an_explicit_forced_single_account_request() {
        let mut opts = RefreshOptions::default();
        assert_eq!(opts.keychain_access("claude:fyc"), KeychainAccess::Silent);
        opts.force = true;
        assert_eq!(opts.keychain_access("claude:fyc"), KeychainAccess::Silent);
        opts.authorize_keychain = true;
        // Bulk refresh must remain silent even if its caller sets the consent flag.
        assert_eq!(opts.keychain_access("claude:fyc"), KeychainAccess::Silent);
        opts.filter = RefreshFilter::OnlyKey("claude:fyc");
        assert_eq!(opts.keychain_access("claude:fyc"), KeychainAccess::Silent);
        opts.only_key = Some("claude:fyc");
        assert_eq!(
            opts.keychain_access("claude:iquint"),
            KeychainAccess::Silent
        );
        assert_eq!(opts.keychain_access("claude:local"), KeychainAccess::Silent);
        assert_eq!(
            opts.keychain_access("claude:fyc"),
            if cfg!(target_os = "macos") {
                KeychainAccess::UserInitiated
            } else {
                KeychainAccess::Silent
            }
        );
        opts.force = false;
        assert_eq!(opts.keychain_access("claude:fyc"), KeychainAccess::Silent);
    }

    #[test]
    fn keychain_access_errors_remain_actionable_across_cache_versions() {
        for status in [
            "unavailable · Keychain access required (macOS -25293).",
            "stale · Keychain access required: authorization was cancelled.",
            "unavailable · Credential access is locked or not granted to Trogdor. Unlock it and grant access, then refresh.",
        ] {
            assert_eq!(needs_keychain_access(status), cfg!(target_os = "macos"));
        }
        for status in [
            "fresh",
            "unavailable · Provider quota unavailable (HTTP 401)",
            "stale",
        ] {
            assert!(!needs_keychain_access(status));
        }
    }

    #[test]
    fn antigravity_wrong_service_cache_is_discarded_but_verified_sources_keep_their_age() {
        let at = crate::now_ms() - 5_000;
        let make = |source| {
            Cached::update(
                absolute_profile("antigravity"),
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
        assert_eq!(saved.len(), 2);
        assert!(!saved.contains_key("antigravity:cli"));
        for key in ["antigravity:current", "codex:unchanged"] {
            assert_eq!(saved[key].checked_at_ms, at);
            assert_eq!(saved[key].limits[0].observed_at, at);
        }
        assert!(is_trogdor_source(SOURCE_ANTIGRAVITY));
    }

    #[test]
    fn authentication_failures_keep_original_age_and_never_confirm_capacity() {
        let at = crate::now_ms() - 30_000;
        let root = absolute_profile("codex");
        for error in [
            http::CredentialAccessError::KeychainLocked("Keychain is locked.".into()),
            http::CredentialAccessError::TokenUnauthorized { status: 401 },
            http::CredentialAccessError::TokenUnauthorized { status: 403 },
            http::CredentialAccessError::AntigravityTokenRefreshPending,
        ] {
            let message = error.to_string();
            let probe = parse_antigravity("Gemini Models\tWeekly Limit Remaining\t0%").unwrap();
            let old = Cached::update(root.clone(), None, Ok((probe, SOURCE)), at);
            let failed = Cached::update(
                root.clone(),
                Some(old),
                Err(anyhow::Error::new(error)),
                at + 30_000,
            );
            assert!(!failed.confirmed);
            assert_eq!(failed.error.as_deref(), Some(message.as_str()));
            assert_eq!(failed.limits[0].observed_at, at);
            assert_eq!(failed.limits[0].used_pct, 100.);
            assert!(failed.limits[0].unconfirmed);
            assert!(!failed.limits[0].fresh(at + 30_000));
            let restored = Cached::from_persisted(failed.to_persisted()).unwrap();
            assert!(!restored.confirmed);
            assert_eq!(restored.limits[0].observed_at, at);
        }
    }

    #[test]
    fn legacy_cli_cache_is_discarded_without_suppressing_direct_checks() {
        let at = crate::now_ms();
        let probe = parse_antigravity("Gemini Models\tWeekly Limit Remaining\t100%").unwrap();
        let mut legacy =
            Cached::update(absolute_profile("codex"), None, Ok((probe, SOURCE_CLI)), at)
                .to_persisted();
        legacy.cli_attempted_at_ms = at;
        let mut collector = Collector::default();
        collector.load_persisted(BTreeMap::from([("codex:fixture".into(), legacy.clone())]));
        assert!(collector.cache.is_empty());
        // Direct observations survive migration, but the old CLI retry timestamp has no effect.
        legacy.source = Some(SOURCE.into());
        collector.load_persisted(BTreeMap::from([("codex:fixture".into(), legacy)]));
        let restored = &collector.cache["codex:fixture"];
        assert!(!restored.within_interval(45, at + 46_000));
        assert_eq!(restored.to_persisted().cli_attempted_at_ms, 0);
        assert_eq!(restored.limits[0].observed_at, at);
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
                reset_credits: None,
                extra_usage: None,
                retry_at_ms: 0,
                rate_limit_attempts: 0,
                native_attempted_at_ms: 0,
                session_refresh_attempted_at_ms: 0,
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

        // Inactive account was checked 4h ago -> with an explicit 24h standby override it must NOT
        // re-probe yet (zero idle SQLite writes), must surface standby_daily, and must NEVER mark a
        // 4h-old limit fresh.
        let dirty = restarted
            .refresh_with_options(
                &mut snapshot,
                &home,
                &settings,
                RefreshOptions {
                    standby_quota_secs: 86_400,
                    ..Default::default()
                },
            )
            .await;
        assert!(!dirty);
        let a = &snapshot.accounts[0];
        assert_eq!(a.quota_status, "standby_daily");
        assert_eq!(a.limits.len(), 1);
        assert_eq!(a.limits[0].used_pct, 22.0);
        assert_eq!(a.limits[0].observed_at, four_hours_ago);
        assert!(!a.limits[0].fresh(now));

        // Under the default 30m keep-fresh standby cadence, a 4h-old check IS due and re-probes!
        let dirty_default = restarted
            .refresh_scheduled(&mut snapshot, &home, &settings, false)
            .await;
        assert!(dirty_default);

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
                        remaining_count: None,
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
            reset_credits: None,
            extra_usage: None,
            retry_at_ms: 0,
            rate_limit_attempts: 0,
            native_attempted_at_ms: 0,
            session_refresh_attempted_at_ms: 0,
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
    async fn full_refresh_checks_cached_idle_accounts_in_both_ownership_namespaces() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().canonicalize().unwrap();
        let store_root = home.join("store");
        let mut collector = Collector::default();
        let observed = crate::now_ms() - 60_000;
        let settings = crate::refresh::Settings::default();
        for private in [false, true] {
            let mut snapshot = crate::crew::Snapshot::default();
            for i in 0..10 {
                let root = if private {
                    store_root.join(format!("profiles/account-{i}/.codex"))
                } else {
                    home.join(format!(".codex-account-{i}"))
                };
                std::fs::create_dir_all(&root).unwrap();
                // Invalid credentials make a real direct read fail before any network call.
                std::fs::write(root.join("auth.json"), b"{}").unwrap();
                let key = format!("codex:account-{i}");
                collector.cache.insert(
                    cache_key(private, &key),
                    Cached::update(
                        root.clone(),
                        None,
                        Ok((
                            Probe {
                                windows: vec![QuotaWindow {
                                    key: "weekly".into(),
                                    label: "Weekly".into(),
                                    used_pct: i as f64,
                                    resets_at_ms: Some(observed + 86_400_000),
                                }],
                                ..Default::default()
                            },
                            SOURCE,
                        )),
                        observed,
                    ),
                );
                snapshot.accounts.push(crate::crew::Account {
                    key,
                    id: format!("account-{i}"),
                    harness: "codex".into(),
                    root,
                    active: false,
                    ..Default::default()
                });
            }
            let opts = RefreshOptions {
                store_root: private.then_some(store_root.as_path()),
                ..Default::default()
            };
            assert!(
                !collector
                    .refresh_with_options(&mut snapshot, &home, &settings, opts)
                    .await
            );
            assert!(
                collector
                    .refresh_with_options(
                        &mut snapshot,
                        &home,
                        &settings,
                        RefreshOptions {
                            force: true,
                            ..opts
                        }
                    )
                    .await
            );
            for account in &snapshot.accounts {
                assert!(account.quota_checked_at > observed);
                assert_eq!(account.limits[0].observed_at, observed);
                assert!(account.limits[0].unconfirmed);
                assert!(!account.limits[0].fresh(crate::now_ms()));
                assert!(!collector.cache[&cache_key(private, &account.key)].confirmed);
            }
            assert!(
                !collector
                    .refresh_with_options(&mut snapshot, &home, &settings, opts)
                    .await
            );
        }
        assert_eq!(collector.cache.len(), 20);
    }

    #[tokio::test]
    async fn quota_probe_stays_strictly_in_process() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&root).unwrap();
        let err = probe(Provider::Antigravity, &root, false)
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
    fn standby_interval_is_strictly_bounded() {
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
                reset_credits: None,
                extra_usage: None,
                retry_at_ms: 0,
                rate_limit_attempts: 0,
                native_attempted_at_ms: 0,
                session_refresh_attempted_at_ms: 0,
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
                reset_credits: None,
                extra_usage: None,
                retry_at_ms: 0,
                rate_limit_attempts: 0,
                native_attempted_at_ms: 0,
                session_refresh_attempted_at_ms: 0,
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
    async fn lagging_elapsed_reset_and_failed_reads_respect_poll_cadence() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().canonicalize().unwrap();
        let lag_root = home.join(".codex-lag");
        let locked_root = home.join(".claude-locked");
        std::fs::create_dir(&lag_root).unwrap();
        std::fs::create_dir(&locked_root).unwrap();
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
                reset_credits: None,
                extra_usage: None,
                retry_at_ms: 0,
                rate_limit_attempts: 0,
                native_attempted_at_ms: 0,
                session_refresh_attempted_at_ms: 0,
            },
        );
        // A failed direct read remains throttled by the normal polling cadence.
        collector.cache.insert(
            "claude:locked".into(),
            Cached {
                root: locked_root.clone(),
                checked: Some(Instant::now() - Duration::from_secs(10)),
                checked_at_ms: now - 10_000,
                limits: vec![],
                plan: None,
                confirmed: false,
                error: Some("Direct quota unavailable.".into()),
                source: SOURCE,
                reset_credits: None,
                extra_usage: None,
                retry_at_ms: 0,
                rate_limit_attempts: 0,
                native_attempted_at_ms: 0,
                session_refresh_attempted_at_ms: 0,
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
                    root: locked_root.clone(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let settings = crate::refresh::Settings::default(); // base_interval = 45s
        let dirty = collector
            .refresh_with_options(&mut snap, &home, &settings, RefreshOptions::default())
            .await;
        // Neither recently checked account may trigger repeated probes or writes.
        assert!(!dirty);
        assert_eq!(
            collector.cache["claude:locked"].error.as_deref(),
            Some("Direct quota unavailable.")
        );

        // A backward wall-clock jump must still leave a valid failed observation.
        let first = Cached::update(
            locked_root.clone(),
            None,
            Err(anyhow::anyhow!("read failed")),
            20_000,
        );
        let second = Cached::update(
            locked_root,
            Some(first),
            Err(anyhow::anyhow!("read failed")),
            18_000,
        );
        assert!(Cached::from_persisted(second.to_persisted()).is_some());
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
                reset_credits: None,
                extra_usage: None,
                retry_at_ms: 0,
                rate_limit_attempts: 0,
                native_attempted_at_ms: 0,
                session_refresh_attempted_at_ms: 0,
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

    #[test]
    fn parse_claude_prefers_precise_values_and_deduplicates_limits_array() {
        // 1. Legacy fields with utilization_precise override rounded integer utilization.
        let legacy_precise = parse_claude(&json!({
            "rate_limits_available": true,
            "subscription_type": "max",
            "rate_limits": {
                "five_hour": {
                    "utilization": 22,
                    "utilization_precise": 21.6,
                    "resets_at": "2026-12-07T14:00:00Z"
                },
                "seven_day": {
                    "utilization": 82,
                    "utilization_precise": 81.4,
                    "resets_at": "2026-12-10T14:00:00Z"
                },
                "seven_day_opus": {
                    "utilization": 15,
                    "utilization_precise": 14.25
                },
                "seven_day_sonnet": {
                    "utilization": 9,
                    "utilization_precise": null
                },
                "model_scoped": [
                    {
                        "display_name": "Fable",
                        "utilization": 37,
                        "utilization_precise": 36.8,
                        "resets_at": "2026-12-10T14:00:00Z"
                    }
                ]
            }
        }))
        .unwrap();
        assert_eq!(legacy_precise.windows.len(), 5);
        assert_eq!(legacy_precise.windows[0].used_pct, 21.6);
        assert_eq!(legacy_precise.windows[1].used_pct, 81.4);
        assert_eq!(legacy_precise.windows[2].used_pct, 14.25);
        // Null utilization_precise falls back to valid coarse utilization.
        assert_eq!(legacy_precise.windows[3].used_pct, 9.0);
        assert_eq!(legacy_precise.windows[4].label, "Weekly · Fable");
        assert_eq!(legacy_precise.windows[4].used_pct, 36.8);

        // 2. Pure limits[] payload (no legacy five_hour/seven_day/model_scoped fields).
        let limits_only = parse_claude(&json!({
            "rate_limits_available": true,
            "rate_limits": {
                "limits": [
                    {
                        "kind": "five_hour",
                        "percent": 12,
                        "percent_precise": 11.7,
                        "resets_at": "2026-12-07T14:00:00Z"
                    },
                    {
                        "kind": "weekly_all",
                        "percent": 55,
                        "percent_precise": 54.3,
                        "resets_at": "2026-12-10T14:00:00Z"
                    },
                    {
                        "kind": "weekly_scoped",
                        "percent": 31,
                        "percent_precise": 30.9,
                        "resets_at": "2026-12-10T14:00:00Z",
                        "scope": {"model": {"display_name": "Fable"}}
                    },
                    {
                        "kind": "future_unknown_kind",
                        "percent": 99
                    }
                ]
            }
        }))
        .unwrap();
        assert_eq!(limits_only.windows.len(), 3);
        assert_eq!(limits_only.windows[0].key, "five-hour");
        assert_eq!(limits_only.windows[0].label, "5-hour · All models");
        assert_eq!(limits_only.windows[0].used_pct, 11.7);
        assert_eq!(limits_only.windows[1].key, "weekly");
        assert_eq!(limits_only.windows[1].label, "Weekly · All models");
        assert_eq!(limits_only.windows[1].used_pct, 54.3);
        assert_eq!(limits_only.windows[2].key, "weekly-model-0");
        assert_eq!(limits_only.windows[2].label, "Weekly · Fable");
        assert_eq!(limits_only.windows[2].used_pct, 30.9);

        // 3. Combined legacy + limits[] deduplicates by key/label and upgrades coarse to precise.
        let combined = parse_claude(&json!({
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": {"utilization": 22, "resets_at": "2026-12-07T14:00:00Z"},
                "seven_day": {"utilization": 82},
                "model_scoped": [{"display_name": "Fable", "utilization": 37}],
                "limits": [
                    {"kind": "five_hour", "percent": 22, "percent_precise": 21.6, "resets_at": "2026-12-07T14:00:00.203Z"},
                    {"kind": "weekly_all", "percent": 82, "percent_precise": 81.9, "resets_at": "2026-12-10T14:00:00Z"},
                    {"kind": "weekly_scoped", "percent": 37, "percent_precise": 36.7, "scope": {"model": {"display_name": "Fable"}}},
                    {"kind": "weekly_scoped", "percent": 19, "scope": {"model": {"display_name": "Sonnet"}}}
                ]
            }
        }))
        .unwrap();
        assert_eq!(combined.windows.len(), 4);
        assert_eq!(combined.windows[0].used_pct, 21.6);
        assert_eq!(combined.windows[1].used_pct, 81.9);
        assert!(combined.windows[1].resets_at_ms.is_some());
        assert_eq!(combined.windows[2].label, "Weekly · Fable");
        assert_eq!(combined.windows[2].used_pct, 36.7);
        assert_eq!(combined.windows[3].label, "Weekly · Sonnet");
        assert_eq!(combined.windows[3].used_pct, 19.0);

        // 4. limits[] falls back to utilization_precise / utilization when percent* absent or null.
        let limits_util_fallback = parse_claude(&json!({
            "rate_limits_available": true,
            "rate_limits": {
                "limits": [
                    {
                        "kind": "five_hour",
                        "utilization": 42,
                        "utilization_precise": 41.75
                    },
                    {
                        "kind": "weekly_all",
                        "percent": null,
                        "utilization": 63
                    }
                ]
            }
        }))
        .unwrap();
        assert_eq!(limits_util_fallback.windows.len(), 2);
        assert_eq!(limits_util_fallback.windows[0].used_pct, 41.75);
        assert_eq!(limits_util_fallback.windows[1].used_pct, 63.0);

        // 5. Hostile out-of-range or non-numeric precise_key MUST FAIL CLOSED (never fall back to coarse).
        for bad in [
            json!({"seven_day": {"utilization": 9, "utilization_precise": 105.0}}),
            json!({"seven_day": {"utilization": 9, "utilization_precise": -0.5}}),
            json!({"seven_day": {"utilization": 9, "utilization_precise": "12.3"}}),
            json!({"limits": [{"kind": "weekly_all", "percent": 101}]}),
            json!({"limits": [{"kind": "weekly_all", "percent": 9, "percent_precise": 105.0}]}),
            json!({"limits": [{"kind": "weekly_all", "percent": 9, "percent_precise": "bad"}]}),
            json!({"limits": [{"kind": "weekly_all", "utilization": 9, "utilization_precise": 105.0}]}),
        ] {
            assert!(
                parse_claude(&json!({
                    "rate_limits_available": true,
                    "rate_limits": bad
                }))
                .is_err(),
                "expected fail-closed error for {bad}"
            );
        }

        // 6. Claude five_hour_all, five_hour_scoped, group=five_hour, and optional reset_credits.
        let five_h_variants = parse_claude(&json!({
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": null,
                "limits": [
                    {
                        "kind": "five_hour_all",
                        "percent_precise": 18.5,
                        "resets_at": "2026-12-06T01:00:00Z"
                    },
                    {
                        "kind": "five_hour_scoped",
                        "percent": 60,
                        "scope": {"model": {"display_name": "Fable"}},
                        "resets_at": "2026-12-06T01:00:00Z"
                    },
                    {
                        "kind": "weekly_all",
                        "percent_precise": 70.9,
                        "resets_at": "2026-12-09T01:00:00Z"
                    }
                ],
                "reset_credits": {
                    "available_count": 2,
                    "items": [
                        {"title": "Claude promo reset", "status": "available", "expires_at": "2030-01-01T00:00:00Z"}
                    ]
                }
            }
        }))
        .unwrap();
        assert_eq!(five_h_variants.windows.len(), 3);
        assert_eq!(five_h_variants.windows[0].label, "5-hour · All models");
        assert_eq!(five_h_variants.windows[0].used_pct, 18.5);
        assert_eq!(five_h_variants.windows[1].label, "5-hour · Fable");
        assert_eq!(five_h_variants.windows[1].used_pct, 60.0);
        assert_eq!(five_h_variants.windows[2].label, "Weekly · All models");
        let rc = five_h_variants
            .reset_credits
            .expect("embedded reset credits");
        assert_eq!(rc.available_count, 2);
        assert_eq!(rc.items.len(), 1);
        assert_eq!(rc.items[0].title, "Claude promo reset");

        // 7. Unknown kind with group == "five_hour" still captures 5-hour window; oversized reset_credits ignored.
        let group_fallback = parse_claude(&json!({
            "rate_limits_available": true,
            "rate_limits": {
                "limits": [
                    {"kind": "rolling_burst", "group": "five_hour", "percent": 33.0}
                ],
                "reset_credits": {"available_count": 999999}
            }
        }))
        .unwrap();
        assert_eq!(group_fallback.windows.len(), 1);
        assert_eq!(group_fallback.windows[0].label, "5-hour · All models");
        assert_eq!(group_fallback.windows[0].used_pct, 33.0);
        assert!(group_fallback.reset_credits.is_none());
    }

    #[tokio::test]
    async fn forced_refresh_overwrites_prior_cached_pre_signin_failure_and_flags_403() {
        assert!(is_quota_forbidden(
            "unavailable · Signed in, but provider denied quota access (HTTP 403)."
        ));
        assert!(!is_quota_forbidden(
            "unavailable · Provider sign-in expired or unauthorized (HTTP 401)."
        ));
        assert!(!is_quota_forbidden("unavailable · HTTP 429"));

        let d = tempfile::tempdir().unwrap();
        let home = d.path().canonicalize().unwrap();
        let store_root = home.join("store");
        let root = store_root.join("profiles/tokenburner000/.gemini/antigravity-cli");
        std::fs::create_dir_all(&root).unwrap();
        // Write an invalid credential file BEFORE seeding the prior failure so its mtime
        // is not newer than `prior.checked_at_ms`; when a probe runs (only on force=true),
        // it executes locally (never touching live network) and produces a distinct error
        // ("Saved credential is invalid.") proving it re-probed.
        let token_path = root.join("antigravity-oauth-token");
        std::fs::write(&token_path, b"not-json").unwrap();
        let token_mtime_ms = std::fs::metadata(&token_path)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let now = crate::now_ms().max(token_mtime_ms);

        // Seed a recent pre-sign-in failure inside base_interval.
        let prior = Cached::update(
            root.clone(),
            None,
            Err(anyhow::anyhow!(
                "This Antigravity profile has no readable sign-in."
            )),
            now,
        );
        let mut collector = Collector::default();
        collector
            .cache
            .insert("private:antigravity:tokenburner000".into(), prior);

        let mut snapshot = crate::crew::Snapshot {
            accounts: vec![crate::crew::Account {
                key: "antigravity:tokenburner000".into(),
                id: "tokenburner000".into(),
                harness: "antigravity".into(),
                root: root.clone(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let settings = crate::refresh::Settings::default();

        // Without force and without a newer auth file write, recent failure stays throttled.
        let changed_unforced = collector
            .refresh_with_options(
                &mut snapshot,
                &home,
                &settings,
                RefreshOptions {
                    store_root: Some(store_root.as_path()),
                    force: false,
                    ..Default::default()
                },
            )
            .await;
        assert!(!changed_unforced);
        assert!(
            snapshot.accounts[0]
                .quota_status
                .contains("no readable sign-in"),
            "{}",
            snapshot.accounts[0].quota_status
        );

        // With force = true (e.g. immediately after sign-in), collector bypasses base_interval
        // and overwrites the stale pre-sign-in failure.
        let changed_forced = collector
            .refresh_with_options(
                &mut snapshot,
                &home,
                &settings,
                RefreshOptions {
                    store_root: Some(store_root.as_path()),
                    force: true,
                    ..Default::default()
                },
            )
            .await;
        assert!(changed_forced);
        assert!(
            snapshot.accounts[0]
                .quota_status
                .contains("Saved credential is invalid"),
            "{}",
            snapshot.accounts[0].quota_status
        );
    }

    #[tokio::test]
    async fn antigravity_refresh_pending_backs_off_beyond_45s_and_rechecks_on_force_or_file_update()
    {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().canonicalize().unwrap();
        let root = home.join(".crew-homes/antigravity-standby/.gemini/antigravity-cli");
        std::fs::create_dir_all(&root).unwrap();
        let token_path = root.join("antigravity-oauth-token");
        std::fs::write(
            &token_path,
            r#"{"token":{"access_token":"ya29.expired","refresh_token":"1//valid-refresh","expiry":"2020-01-01T00:00:00Z"}}"#,
        )
        .unwrap();

        let now = crate::now_ms();
        let mut collector = Collector::default();
        let mut snapshot = crate::crew::Snapshot {
            accounts: vec![crate::crew::Account {
                key: "antigravity:standby".into(),
                id: "standby".into(),
                harness: "antigravity".into(),
                active: false,
                root: root.clone(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let settings = crate::refresh::Settings::default(); // base_interval = 45s

        // 1. Initial probe locally detects expired token + refresh_token without touching network.
        let changed = collector
            .refresh_with_options(&mut snapshot, &home, &settings, RefreshOptions::default())
            .await;
        assert!(changed);
        assert!(
            is_antigravity_refresh_pending(&snapshot.accounts[0].quota_status),
            "{}",
            snapshot.accounts[0].quota_status
        );
        assert!(!is_antigravity_refresh_pending("fresh"));
        assert!(!is_antigravity_refresh_pending(
            "unavailable · Provider sign-in expired or unauthorized (HTTP 401)."
        ));

        // 2. Simulate 120s elapsed (> 45s base_interval, < 600s REFRESH_PENDING_RETRY_SECS):
        // background poll MUST NOT hammer the expired standby token every 45s.
        {
            let cached = collector.cache.get_mut("antigravity:standby").unwrap();
            cached.checked = Some(Instant::now() - Duration::from_secs(120));
            cached.checked_at_ms = now + 10_000; // newer than existing file mtime
        }
        let changed_after_120s = collector
            .refresh_with_options(&mut snapshot, &home, &settings, RefreshOptions::default())
            .await;
        assert!(
            !changed_after_120s,
            "refresh-pending standby token must back off past 45s base_interval"
        );

        // 3. Explicit force=true ("Check quota now") ALWAYS re-checks immediately.
        std::fs::write(&token_path, b"not-json").unwrap();
        let changed_forced = collector
            .refresh_with_options(
                &mut snapshot,
                &home,
                &settings,
                RefreshOptions {
                    force: true,
                    only_key: Some("antigravity:standby"),
                    ..Default::default()
                },
            )
            .await;
        assert!(changed_forced);
        assert!(
            snapshot.accounts[0]
                .quota_status
                .contains("Saved credential is invalid"),
            "{}",
            snapshot.accounts[0].quota_status
        );

        // 4. Re-seed refresh-pending with checked_at_ms older than the token file's mtime
        // (simulating user running Launch CLI which rewrites antigravity-oauth-token on disk):
        // next unforced background tick detects the newer mtime and immediately re-probes!
        collector.cache.insert(
            "antigravity:standby".into(),
            Cached {
                root: root.clone(),
                checked: Some(Instant::now() - Duration::from_secs(5)),
                checked_at_ms: now - 60_000,
                limits: Vec::new(),
                plan: None,
                confirmed: false,
                error: Some(http::ANTIGRAVITY_REFRESH_PENDING_MSG.into()),
                source: SOURCE_ANTIGRAVITY,
                reset_credits: None,
                extra_usage: None,
                retry_at_ms: 0,
                rate_limit_attempts: 0,
                native_attempted_at_ms: 0,
                session_refresh_attempted_at_ms: 0,
            },
        );
        let changed_on_file_update = collector
            .refresh_with_options(&mut snapshot, &home, &settings, RefreshOptions::default())
            .await;
        assert!(
            changed_on_file_update,
            "rewritten token file must immediately trigger unforced recheck"
        );
        assert!(
            snapshot.accounts[0]
                .quota_status
                .contains("Saved credential is invalid"),
            "{}",
            snapshot.accounts[0].quota_status
        );
    }

    #[test]
    fn claude_cedar_ember_and_antigravity_banked_resets_parse_accurately_and_reject_hostile() {
        let now = 1_796_000_000_000_i64; // 2026-11-30 UTC
        // 1. Claude cedar_ember with active grants (multi-count + Fable + paused + expired + bidi label)
        let ember_payload = json!({
            "cedar_ember": {
                "eligible": true,
                "grants": [
                    {
                        "id": "g1",
                        "label": "5-hour reset\u{0007}\u{202E}",
                        "resets_left": 2,
                        "ends_at": "2026-12-20T00:00:00Z",
                        "paused": false,
                        "usable_now": false,
                        "use_requires_limit": true,
                        "type": "session"
                    },
                    {
                        "id": "g2",
                        "resets_left": 1,
                        "ends_at": "2026-12-15T00:00:00Z",
                        "paused": false,
                        "gives_back_weekly": true
                    },
                    {
                        "id": "g3-paused",
                        "label": "Paused grant",
                        "resets_left": 3,
                        "ends_at": "2026-12-25T00:00:00Z",
                        "paused": true
                    },
                    {
                        "id": "g4-expired",
                        "label": "Expired grant",
                        "resets_left": 1,
                        "ends_at": "2020-01-01T00:00:00Z",
                        "paused": false
                    },
                    {
                        "id": "g5-zero",
                        "resets_left": 0,
                        "ends_at": "2026-12-25T00:00:00Z",
                        "paused": false,
                        "clears": ["seven_day"]
                    }
                ]
            }
        });
        let rc = parse_claude_cedar_ember(&ember_payload, now).unwrap();
        assert_eq!(rc.available_count, 3);
        assert_eq!(rc.items[0].title, "5-hour reset");
        assert_eq!(rc.items[0].status, "available");
        assert_eq!(rc.items[0].remaining_count, Some(2));
        assert_eq!(rc.items[1].title, "Fable reset");
        assert_eq!(rc.items[1].status, "available");
        assert_eq!(rc.items[1].remaining_count, None);

        // 2. Claude eligible: false -> verified 0; cedar_ember: null -> None (never fabricates 0)
        let ineligible = parse_claude_cedar_ember(
            &json!({"cedar_ember": {"eligible": false, "grants": [{"resets_left": 5}]}}),
            now,
        )
        .unwrap();
        assert_eq!(ineligible.available_count, 0);
        assert!(ineligible.items.is_empty());
        assert!(parse_claude_cedar_ember(&json!({"cedar_ember": null}), now).is_none());

        // 3. Hostile Claude cedar_ember payloads fail closed (None)
        let too_many_grants: Vec<Value> = (0..65).map(|_| json!({"resets_left": 1})).collect();
        for hostile in [
            json!({"cedar_ember": {"eligible": true, "grants": [{"resets_left": 5000}]}}),
            json!({"cedar_ember": {"eligible": true, "grants": [{"resets_left": 600}, {"resets_left": 600}]}}),
            json!({"cedar_ember": {"eligible": true, "grants": too_many_grants}}),
            json!({"cedar_ember": {"eligible": true, "grants": "bad"}}),
        ] {
            assert!(parse_claude_cedar_ember(&hostile, now).is_none());
        }

        // 4. parse_claude wires cedar_ember directly into Probe.reset_credits
        let claude_probe = parse_claude(&json!({
            "rate_limits_available": true,
            "rate_limits": {
                "seven_day": {"utilization": 25.0, "resets_at": "2026-12-07T14:00:00Z"},
                "cedar_ember": {
                    "eligible": true,
                    "grants": [{"resets_left": 2, "paused": false, "type": "weekly", "ends_at": "2026-12-31T00:00:00Z"}]
                }
            }
        }))
        .unwrap();
        let claude_rc = claude_probe.reset_credits.unwrap();
        assert_eq!(claude_rc.available_count, 2);
        assert_eq!(claude_rc.items[0].title, "Weekly reset");
        assert_eq!(claude_rc.items[0].remaining_count, Some(2));

        // 5. Antigravity bankedResets (Proto3 omitted -> verified 0; USAGE_BELOW_THRESHOLD still available; PLAN_MANAGER_ONLY excluded)
        let agy_empty = parse_antigravity_banked_resets(&json!({}), now).unwrap();
        assert_eq!(agy_empty.available_count, 0);
        assert!(agy_empty.items.is_empty());

        let agy_rc = parse_antigravity_banked_resets(
            &json!({
                "bankedResets": [
                    {
                        "resetId": "r1",
                        "displayLabel": "Gemini Weekly Reset\u{202E}",
                        "expireTime": "2026-12-20T00:00:00Z",
                        "claimable": false,
                        "ineligibleReason": "QUOTA_SUMMARY_BANKED_RESET_INELIGIBLE_REASON_USAGE_BELOW_THRESHOLD",
                        "remainingCount": 2
                    },
                    {
                        "resetId": "r2",
                        "displayLabel": "Claimable single",
                        "expireTime": "2026-12-22T00:00:00Z",
                        "claimable": true
                    },
                    {
                        "resetId": "r3",
                        "displayLabel": "Admin only",
                        "expireTime": "2026-12-22T00:00:00Z",
                        "ineligibleReason": "QUOTA_SUMMARY_BANKED_RESET_INELIGIBLE_REASON_PLAN_MANAGER_ONLY",
                        "remainingCount": 4
                    },
                    {
                        "resetId": "r4",
                        "displayLabel": "Expired reset",
                        "expireTime": "2020-01-01T00:00:00Z",
                        "claimable": true,
                        "remainingCount": 1
                    }
                ]
            }),
            now,
        )
        .unwrap();
        assert_eq!(agy_rc.available_count, 3);
        assert_eq!(agy_rc.items[0].title, "Gemini Weekly Reset");
        assert_eq!(agy_rc.items[0].status, "available");
        assert_eq!(agy_rc.items[0].remaining_count, Some(2));
        assert_eq!(agy_rc.items[1].title, "Claimable single");
        assert_eq!(agy_rc.items[1].status, "available");
        assert_eq!(agy_rc.items[1].remaining_count, None);

        // 6. Hostile Antigravity bankedResets fail closed
        for bad in [
            json!({"bankedResets": "not-an-array"}),
            json!({"bankedResets": [{"remainingCount": 5000}]}),
            json!({"bankedResets": [{"remainingCount": -1}]}),
        ] {
            assert!(parse_antigravity_banked_resets(&bad, now).is_err());
        }

        // 7. Codex reset_type title formatting, omitted active status, redeemed_at exclusion, applicable_available_count fallback
        let codex_rc = parse_reset_credits(
            &json!({
                "credits": [
                    {
                        "credit_id": "c1",
                        "reset_type": "five_hour",
                        "expires_at": "2026-12-20T00:00:00Z"
                    },
                    {
                        "credit_id": "c2",
                        "reset_type": "weekly",
                        "redeemed_at": "2026-11-29T00:00:00Z"
                    }
                ]
            }),
            now,
        )
        .unwrap();
        assert_eq!(codex_rc.available_count, 1);
        assert_eq!(codex_rc.items[0].title, "5-hour reset");
        assert_eq!(codex_rc.items[0].status, "available");
        assert_eq!(codex_rc.items[1].title, "Weekly reset");
        assert_eq!(codex_rc.items[1].status, "redeemed");

        let codex_applicable =
            parse_reset_credits(&json!({"applicable_available_count": 2}), now).unwrap();
        assert_eq!(codex_applicable.available_count, 2);
    }

    #[test]
    fn needs_reauth_classifies_auth_expiry_excludes_429_and_keychain_and_detects_rewritten_auth() {
        for status in [
            "auth_required",
            "unavailable · Provider sign-in expired or unauthorized (HTTP 401). Open the native provider to refresh sign-in.",
            "stale · Signed in, but provider denied quota access (HTTP 403).",
            "unavailable · Antigravity 60m session token expired (refresh token saved). Click Launch CLI once to refresh session, then Check quota now.",
            "unavailable · Claude sign-in is unavailable.",
            "unavailable · Claude sign-in is required. Open Claude to continue.",
            "unavailable · Gemini CLI sign-in not found. Click Launch CLI to sign in.",
            "unavailable · Profile folder does not exist on disk. Click Launch CLI to recreate and sign in.",
        ] {
            assert!(needs_reauth(status), "expected needs_reauth for: {status}");
            assert!(!reauth_reason(status).is_empty());
        }
        for non_reauth in [
            "",
            "fresh",
            "standby_daily",
            "unavailable · Provider temporarily limited quota checks (HTTP 429). Next automatic check after cooldown.",
            "unavailable · Keychain access required (macOS -25293). Choose Allow Keychain access, then approve the macOS dialog.",
            "stale · Provider quota request failed (HTTP 503). Trogdor will check again automatically.",
        ] {
            assert!(
                !needs_reauth(non_reauth),
                "must NOT trigger reauth for: {non_reauth}"
            );
        }

        // Auth file modification detection triggers immediate recheck after CLI re-auth and ignores symlinks.
        let dir = tempfile::tempdir().unwrap();
        let now = crate::now_ms();
        let claude_root = dir.path().join(".claude-fyc");
        std::fs::create_dir(&claude_root).unwrap();
        std::fs::write(claude_root.join(".claude.json"), "{}").unwrap();
        assert!(auth_file_modified_after(
            "claude",
            &claude_root,
            now - 60_000,
            now
        ));
        assert!(!auth_file_modified_after(
            "claude",
            &claude_root,
            now + 60_000,
            now
        ));
        let codex_root = dir.path().join(".codex-work");
        std::fs::create_dir(&codex_root).unwrap();
        std::fs::write(codex_root.join("auth.json"), "{}").unwrap();
        assert!(auth_file_modified_after(
            "codex",
            &codex_root,
            now - 60_000,
            now
        ));
        #[cfg(unix)]
        {
            let sym_root = dir.path().join(".codex-sym");
            std::fs::create_dir(&sym_root).unwrap();
            std::os::unix::fs::symlink(codex_root.join("auth.json"), sym_root.join("auth.json"))
                .unwrap();
            assert!(!auth_file_modified_after(
                "codex",
                &sym_root,
                now - 60_000,
                now
            ));
        }
    }

    #[tokio::test]
    async fn non_native_root_named_local_never_authorizes_personal_keychain_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let real_native_claude = home.join(".claude");
        let real_native_agy = home.join(".gemini/antigravity-cli");
        let spoofed_claude = home.join(".claude-spoof");
        let spoofed_agy = home.join(".crew-homes/spoof/.gemini/antigravity-cli");
        std::fs::create_dir_all(&real_native_claude).unwrap();
        std::fs::create_dir_all(&real_native_agy).unwrap();
        std::fs::create_dir_all(&spoofed_claude).unwrap();
        std::fs::create_dir_all(&spoofed_agy).unwrap();
        // Local invalid `.credentials.json` keeps the Claude HTTP probe offline (never touching
        // the host macOS Keychain) while exercising `is_native_account_root` on post-probe recovery.
        std::fs::write(spoofed_claude.join(".credentials.json"), "invalid").unwrap();

        // Personal native $HOME/.claude.json holds personal native quota & UUID; spoofed dir has none.
        let now = crate::now_ms();
        std::fs::write(
            home.join(".claude.json"),
            json!({
                "oauthAccount": { "accountUuid": "personal-native-uuid" },
                "cachedUsageUtilization": {
                    "accountUuid": "personal-native-uuid",
                    "fetchedAtMs": now - 5_000,
                    "utilization": { "seven_day": { "utilization": 7.0 } }
                }
            })
            .to_string(),
        )
        .unwrap();

        assert!(is_native_account_root(
            false,
            "local",
            "claude",
            &home,
            &real_native_claude
        ));
        assert!(is_native_account_root(
            false,
            "antigravity-local",
            "antigravity",
            &home,
            &real_native_agy
        ));
        assert!(!is_native_account_root(
            false,
            "local",
            "claude",
            &home,
            &spoofed_claude
        ));
        assert!(!is_native_account_root(
            false,
            "claude-local",
            "claude",
            &home,
            &spoofed_claude
        ));
        assert!(!is_native_account_root(
            false,
            "antigravity-local",
            "antigravity",
            &home,
            &spoofed_agy
        ));
        assert!(!is_native_account_root(
            true,
            "local",
            "claude",
            &home,
            &real_native_claude
        ));

        let mut snap = crate::crew::Snapshot {
            accounts: vec![
                crate::crew::Account {
                    key: "antigravity:antigravity-local".into(),
                    id: "antigravity-local".into(),
                    harness: "antigravity".into(),
                    root: spoofed_agy,
                    ..Default::default()
                },
                crate::crew::Account {
                    key: "claude:claude-local".into(),
                    id: "claude-local".into(),
                    harness: "claude".into(),
                    root: spoofed_claude,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut collector = Collector::default();
        collector
            .refresh_with_options(
                &mut snap,
                &home,
                &Default::default(),
                RefreshOptions {
                    force: true,
                    allow_native_fallback: true,
                    ..Default::default()
                },
            )
            .await;

        // Antigravity spoofed `antigravity-local` fails at `ensure!(native, ...)` before personal Keychain lookup.
        assert!(
            snap.accounts[0]
                .quota_status
                .contains("This Antigravity profile has no readable sign-in"),
            "non-native antigravity-local must reject personal Keychain fallback: {}",
            snap.accounts[0].quota_status
        );
        // Claude spoofed `claude-local` must never read $HOME/.claude.json or personal native Keychain.
        assert!(snap.accounts[1].limits.is_empty());
    }

    #[tokio::test]
    async fn uncached_native_claude_projection_persists_round_trip_without_arming_native_retry_or_leaking_outside_filter()
     {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let claude_a = home.join(".claude-a");
        let claude_b = home.join(".claude-b");
        let codex_target = home.join(".codex-target");
        std::fs::create_dir_all(&claude_a).unwrap();
        std::fs::create_dir_all(&claude_b).unwrap();
        std::fs::create_dir_all(&codex_target).unwrap();
        std::fs::write(codex_target.join("auth.json"), "invalid").unwrap();

        let now = crate::now_ms();
        let observed = now - 600_000; // 10 minutes ago (< now, and older than default 45s quota_secs)
        for (root, uuid, pct) in [(&claude_a, "uuid-a", 31.0), (&claude_b, "uuid-b", 58.0)] {
            std::fs::write(
                root.join(".claude.json"),
                json!({
                    "oauthAccount": { "accountUuid": uuid },
                    "cachedUsageUtilization": {
                        "accountUuid": uuid,
                        "fetchedAtMs": observed,
                        "utilization": { "seven_day": { "utilization": pct } }
                    }
                })
                .to_string(),
            )
            .unwrap();
        }

        let mut snap = crate::crew::Snapshot {
            accounts: vec![
                crate::crew::Account {
                    key: "codex:target".into(),
                    id: "target".into(),
                    harness: "codex".into(),
                    root: codex_target,
                    ..Default::default()
                },
                crate::crew::Account {
                    key: "claude:a".into(),
                    id: "a".into(),
                    harness: "claude".into(),
                    root: claude_a.clone(),
                    quota_status: "untouched-a".into(),
                    ..Default::default()
                },
                crate::crew::Account {
                    key: "claude:b".into(),
                    id: "b".into(),
                    harness: "claude".into(),
                    root: claude_b.clone(),
                    quota_status: "untouched-b".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        // 1. Targeted `OnlyKey("codex:target")` refresh MUST NOT project or mutate `claude:a` or `claude:b`.
        let mut collector = Collector::default();
        collector
            .refresh_with_options(
                &mut snap,
                &home,
                &Default::default(),
                RefreshOptions {
                    only_key: Some("codex:target"),
                    force: true,
                    allow_native_fallback: true,
                    ..Default::default()
                },
            )
            .await;
        assert!(!collector.cache.contains_key("claude:a"));
        assert!(!collector.cache.contains_key("claude:b"));
        assert_eq!(snap.accounts[1].quota_status, "untouched-a");
        assert_eq!(snap.accounts[2].quota_status, "untouched-b");

        // 2. Targeted `ProviderStandby("codex")` refresh also MUST NOT mutate Claude accounts.
        collector
            .refresh_with_options(
                &mut snap,
                &home,
                &Default::default(),
                RefreshOptions {
                    filter: RefreshFilter::ProviderStandby("codex"),
                    allow_native_fallback: true,
                    ..Default::default()
                },
            )
            .await;
        assert!(!collector.cache.contains_key("claude:a"));
        assert_eq!(snap.accounts[1].quota_status, "untouched-a");

        // 3. Uncached `native_claude::cached` projection (when `claude:a` cannot be probed right now,
        // e.g. probed earlier or projected into an empty cache) constructs `Cached` directly without
        // arming `native_attempted_at_ms` or `checked = Some(Instant::now())`, and survives `from_persisted`.
        let (probe_a, obs_a) =
            native_claude::cached(&claude_a, false, crate::now_ms()).expect("local cache present");
        let projected = Cached::from_local_native_projection(claude_a.clone(), probe_a, obs_a);
        assert_eq!(projected.checked_at_ms, observed);
        assert_eq!(projected.native_attempted_at_ms, 0);
        assert!(projected.checked.is_none());
        let persisted = projected.to_persisted();
        let restored = Cached::from_persisted(persisted)
            .expect("uncached native_claude projection must survive Cached::from_persisted");
        assert_eq!(restored.checked_at_ms, observed);
        assert_eq!(restored.native_attempted_at_ms, 0);
        assert_eq!(restored.limits[0].used_pct, 31.0);

        // 4. End-to-end: populate `claude:a` purely via `Collector::refresh_with_options` empty-cache
        // projection (by making `claude:a` active + confirmed-exempt? No: make `claude:a` hit an invalid
        // `.credentials.json` AFTER testing empty-cache projection via `StandbyOrUnconfirmed` or `OnlyKey`
        // when `claude:a` has invalid `.credentials.json` -> direct probe fails without native CLI attempt ->
        // `native_attempted_at_ms` MUST stay 0, NOT arm 15-min `NATIVE_RETRY_SECS`, and round-trip cleanly!).
        let mut empty_proj_collector = Collector::default();
        // Force skip of `http_jobs` for `claude:a`? Even better: test BOTH empty-cache projection
        // (when `http_jobs` skipped `claude:a`? No, if `claude:a` has no cache entry and passes filter,
        // `http_jobs` runs unless `StandbyOrUnconfirmed` skipped it — wait: if `claude:a` has invalid
        // `.credentials.json`, direct HTTP probe fails with non-NativeQuotaError, then projection runs!).
        // And what if `claude:a` WAS skipped by `http_jobs`? E.g., `StandbyOrUnconfirmed` never skips uncached,
        // or if `http_jobs` JoinError occurred, or direct `export_persisted` -> `load_persisted`:
        std::fs::write(claude_a.join(".credentials.json"), "invalid").unwrap();
        assert!(
            empty_proj_collector
                .refresh_with_options(
                    &mut snap,
                    &home,
                    &Default::default(),
                    RefreshOptions {
                        only_key: Some("claude:a"),
                        allow_native_fallback: true,
                        ..Default::default()
                    },
                )
                .await
        );
        assert_eq!(snap.accounts[2].quota_status, "untouched-b");
        let exported = empty_proj_collector.export_persisted();
        assert_eq!(exported["claude:a"].native_attempted_at_ms, 0);
        let mut reloaded = Collector::default();
        reloaded.load_persisted(exported);
        assert_eq!(reloaded.cache["claude:a"].limits[0].used_pct, 31.0);
        assert_eq!(reloaded.cache["claude:a"].native_attempted_at_ms, 0);

        // Because `native_attempted_at_ms == 0`, once `base_interval` (45s) has elapsed, an unforced
        // refresh is NOT blocked by the 15-minute `NATIVE_RETRY_SECS` (900s) cooldown!
        reloaded.cache.get_mut("claude:a").unwrap().checked = None;
        reloaded.cache.get_mut("claude:a").unwrap().checked_at_ms = now - 60_000;
        assert!(
            reloaded
                .refresh_with_options(
                    &mut snap,
                    &home,
                    &Default::default(),
                    RefreshOptions {
                        only_key: Some("claude:a"),
                        force: false,
                        allow_native_fallback: true,
                        ..Default::default()
                    },
                )
                .await,
            "local projection without native CLI execution must not arm 15-minute NATIVE_RETRY_SECS"
        );
    }

    #[tokio::test]
    async fn background_session_keepalive_defaults_off_validates_persisted_cooldown_and_respects_rate_limits()
     {
        assert!(!RefreshOptions::default().auto_refresh_sessions);

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let root = home.join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&root).unwrap();
        let now = crate::now_ms();
        let soon_iso = chrono::DateTime::from_timestamp_millis(now + 180_000)
            .unwrap()
            .to_rfc3339();
        std::fs::write(
            root.join("antigravity-oauth-token"),
            format!(
                r#"{{"token":{{"access_token":"ya29.expiring","refresh_token":"1//valid-rt","expiry":"{soon_iso}"}}}}"#
            ),
        )
        .unwrap();

        // 1. PersistedQuota validation rejects negative or future session_refresh_attempted_at_ms.
        let valid_persisted = PersistedQuota {
            root: root.clone(),
            checked_at_ms: now - 10_000,
            limits: vec![crate::usage::Limit {
                label: "Gemini · 5h".into(),
                used_pct: 12.0,
                reset_at: Some(now + 3_600_000),
                observed_at: now - 10_000,
                local_budget: false,
                unconfirmed: false,
            }],
            plan: None,
            confirmed: true,
            error: None,
            source: Some(SOURCE_ANTIGRAVITY.into()),
            cli_attempted_at_ms: 0,
            reset_credits: None,
            extra_usage: None,
            retry_at_ms: 0,
            rate_limit_attempts: 0,
            native_attempted_at_ms: 0,
            session_refresh_attempted_at_ms: now - 20_000,
        };
        assert!(Cached::from_persisted(valid_persisted.clone()).is_some());

        let mut bad_neg = valid_persisted.clone();
        bad_neg.session_refresh_attempted_at_ms = -1;
        assert!(Cached::from_persisted(bad_neg).is_none());

        let mut bad_future = valid_persisted.clone();
        bad_future.session_refresh_attempted_at_ms = bad_future.checked_at_ms + 1;
        assert!(Cached::from_persisted(bad_future).is_none());

        // 2. When auto_refresh_sessions is OFF, standby expiring-soon account stays skipped inside standby window.
        let mut snap = crate::crew::Snapshot {
            observed_at: now,
            accounts: vec![crate::crew::Account {
                key: "antigravity:local".into(),
                id: "local".into(),
                harness: "antigravity".into(),
                label: "Antigravity".into(),
                root: root.clone(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut collector = Collector::default();
        collector.load_persisted(BTreeMap::from([(
            "antigravity:local".into(),
            valid_persisted.clone(),
        )]));
        let dirty_off = collector
            .refresh_with_options(
                &mut snap,
                &home,
                &Default::default(),
                RefreshOptions {
                    auto_refresh_sessions: false,
                    standby_quota_secs: 3_600,
                    ..Default::default()
                },
            )
            .await;
        assert!(
            !dirty_off,
            "opt-in disabled must not proactively wake standby"
        );

        // 3. Even when auto_refresh_sessions is ON, an active 15m session_refresh cooldown blocks re-attempt.
        let dirty_cooldown = collector
            .refresh_with_options(
                &mut snap,
                &home,
                &Default::default(),
                RefreshOptions {
                    auto_refresh_sessions: true,
                    standby_quota_secs: 3_600,
                    ..Default::default()
                },
            )
            .await;
        assert!(
            !dirty_cooldown,
            "recent session_refresh_attempted_at_ms must enforce 15m cooldown"
        );

        // 4. Even after cooldown expires, HTTP 429 retry_at_ms strictly blocks background session refresh.
        let mut limited = valid_persisted;
        limited.confirmed = false;
        limited.limits[0].unconfirmed = true;
        limited.session_refresh_attempted_at_ms = 0;
        limited.retry_at_ms = now + 300_000;
        limited.rate_limit_attempts = 1;
        let mut limited_collector = Collector::default();
        limited_collector.load_persisted(BTreeMap::from([("antigravity:local".into(), limited)]));
        let dirty_429 = limited_collector
            .refresh_with_options(
                &mut snap,
                &home,
                &Default::default(),
                RefreshOptions {
                    auto_refresh_sessions: true,
                    standby_quota_secs: 3_600,
                    ..Default::default()
                },
            )
            .await;
        assert!(
            !dirty_429,
            "HTTP 429 cooldown must never be bypassed by background session keep-alive"
        );
    }
}
