//! Provider-wide global reset tracker and Reset Predictor engine.
//!
//! Fetches read-only public reset history and forecasts from allowlisted HTTPS endpoints
//! (`claude-resets.com`, `codex-reset.com`), caches sanitized snapshots in SQLite, and combines
//! provider cadence trends with each account's live personal reset windows and banked credits.
//!
//! Trust boundary: external tracker feeds are strictly advisory telemetry. They NEVER fabricate
//! or renew quota freshness (`Limit::fresh`) and NEVER authorize routing without fresh confirmed
//! account quota.

use crate::quota::ResetCredits;
use crate::usage::Limit;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;

const MAX_FEED_BYTES: usize = 512 * 1024;
const MAX_CACHE_BYTES: usize = 256 * 1024;
const MAX_EVENTS_PER_PROVIDER: usize = 80;
const MIN_RESET_TS_MS: i64 = 1_704_067_200_000; // 2024-01-01T00:00:00Z
const MAX_RESET_TS_MS: i64 = 32_503_680_000_000; // 3000-01-01T00:00:00Z
const DAY_MS: f64 = 86_400_000.0;

pub const CLAUDE_RESETS_URL: &str = "https://claude-resets.com/";
pub const CODEX_RESET_URL: &str = "https://codex-reset.com/";
pub const ANTIGRAVITY_RESET_URL: &str = "https://antigravityreset.com/";
pub const COSTGOAT_RESETS_URL: &str = "https://costgoat.com/resets";

const CLAUDE_RESETS_JSON: &str = "https://claude-resets.com/data/resets.json";
const CLAUDE_SUMMARY_JSON: &str = "https://claude-resets.com/data/summary.json";
const CODEX_FORECAST_JSON: &str = "https://codex-reset.com/api/forecast";
const CODEX_TIMELINE_JSON: &str = "https://codex-reset.com/api/timeline";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResetProvider {
    Claude,
    Codex,
    Antigravity,
    Grok,
}

impl ResetProvider {
    pub const ALL: [Self; 4] = [Self::Claude, Self::Codex, Self::Antigravity, Self::Grok];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Antigravity => "antigravity",
            Self::Grok => "grok",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "antigravity" | "agy" | "gemini" => Some(Self::Antigravity),
            "grok" => Some(Self::Grok),
            _ => None,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::Grok => "Grok",
        }
    }

    pub fn tracker_url(self) -> &'static str {
        match self {
            Self::Claude => CLAUDE_RESETS_URL,
            Self::Codex => CODEX_RESET_URL,
            Self::Antigravity => ANTIGRAVITY_RESET_URL,
            Self::Grok => COSTGOAT_RESETS_URL,
        }
    }

    pub fn tracker_label(self) -> &'static str {
        match self {
            Self::Claude => "claude-resets.com",
            Self::Codex => "codex-reset.com",
            Self::Antigravity => "antigravityreset.com",
            Self::Grok => "costgoat.com/resets",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResetKind {
    Global,
    Banked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlobalResetEvent {
    pub id: String,
    pub provider: ResetProvider,
    pub occurred_at_ms: i64,
    pub kind: ResetKind,
    pub scope: String,
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usable_until_ms: Option<i64>,
    pub source_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExternalCodexForecast {
    pub updated_at_ms: i64,
    pub prob_24h_pct: u8,
    pub prob_48h_pct: u8,
    pub recent_median_days: Option<f64>,
    pub weighted_mean_days: Option<f64>,
    pub accelerating: bool,
    pub confidence: String,
    pub typical_window_utc: Option<String>,
    pub last_reset_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ResetTrackerCache {
    pub fetched_at_ms: i64,
    #[serde(default)]
    pub events: BTreeMap<String, Vec<GlobalResetEvent>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_live_forecast: Option<ExternalCodexForecast>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_errors: Vec<String>,
}

impl ResetTrackerCache {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.fetched_at_ms >= 0 && self.fetched_at_ms <= MAX_RESET_TS_MS,
            "Invalid reset tracker timestamp."
        );
        ensure!(self.events.len() <= 8, "Too many reset tracker providers.");
        for evs in self.events.values() {
            ensure!(
                evs.len() <= MAX_EVENTS_PER_PROVIDER,
                "Too many reset tracker events."
            );
            for ev in evs {
                ensure!(
                    (MIN_RESET_TS_MS..=MAX_RESET_TS_MS).contains(&ev.occurred_at_ms),
                    "Out-of-range reset event timestamp."
                );
            }
        }
        let encoded = serde_json::to_vec(self)?;
        ensure!(
            encoded.len() <= MAX_CACHE_BYTES,
            "Reset tracker cache exceeds size limit."
        );
        Ok(())
    }

    pub fn provider_events(&self, provider: ResetProvider) -> &[GlobalResetEvent] {
        self.events
            .get(provider.as_str())
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetTrend {
    Accelerating,
    Overdue,
    Steady,
    Sparse,
}

impl ResetTrend {
    pub fn label(self) -> &'static str {
        match self {
            Self::Accelerating => "Accelerating",
            Self::Overdue => "Overdue",
            Self::Steady => "Steady",
            Self::Sparse => "Limited history",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderResetForecast {
    pub provider: ResetProvider,
    pub last_reset_at_ms: Option<i64>,
    pub days_since_last: Option<f64>,
    pub total_events: usize,
    pub banked_count: usize,
    pub active_banked_until_ms: Option<i64>,
    pub recent_median_days: Option<f64>,
    pub weighted_mean_days: Option<f64>,
    pub trend: ResetTrend,
    pub prob_24h_pct: u8,
    pub prob_48h_pct: u8,
    pub predicted_next_at_ms: Option<i64>,
    pub typical_window_utc: Option<String>,
    pub confidence: String,
    pub model_source: String,
    pub recent_events: Vec<GlobalResetEvent>,
}

#[derive(Debug, Clone)]
pub struct AccountResetInput {
    pub account_key: String,
    pub label: String,
    pub provider: ResetProvider,
    pub is_active_default: bool,
    pub has_fresh_quota: bool,
    pub limits: Vec<Limit>,
    pub reset_credits: Option<ResetCredits>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PredictorKind {
    /// Low utilization (high unused headroom) before an imminent personal or predicted global reset.
    /// Prioritize burning this account so expiring capacity isn't wasted ("use-it-or-lose-it").
    HarvestBeforeReset,
    /// High utilization (low remaining headroom) with available banked reset credits or active promo window.
    RedeemBankedReset,
    /// High utilization (low remaining headroom) with an imminent personal or predicted reset soon.
    ResetReliefSoon,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResetPredictorSignal {
    pub account_key: String,
    pub label: String,
    pub provider: ResetProvider,
    pub kind: PredictorKind,
    pub is_active_default: bool,
    pub has_fresh_quota: bool,
    pub peak_used_pct: f64,
    pub unused_headroom_pct: f64,
    pub next_personal_reset_ms: Option<i64>,
    pub personal_window_label: Option<String>,
    pub provider_prob_48h_pct: u8,
    pub banked_credits: u32,
    pub headline: String,
    pub detail: String,
    /// Higher score sorts first in recommendations and harvest selection.
    pub priority_score: f64,
}

fn is_unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}'
        )
}

fn clean_text(raw: &str, max_bytes: usize) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        let ch = if ch == '\n' || ch == '\r' || ch == '\t' {
            ' '
        } else if is_unsafe_char(ch) {
            continue;
        } else {
            ch
        };
        if out.len() + ch.len_utf8() > max_bytes {
            break;
        }
        out.push(ch);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clean_https_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.chars().any(is_unsafe_char) {
        return None;
    }
    let parsed = reqwest::Url::parse(trimmed).ok()?;
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    Some(parsed.to_string())
}

fn parse_ts_ms(v: &Value) -> Option<i64> {
    match v {
        Value::String(s) => {
            let trimmed = s.trim();
            if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
                let ms = dt.timestamp_millis();
                return (MIN_RESET_TS_MS..=MAX_RESET_TS_MS)
                    .contains(&ms)
                    .then_some(ms);
            }
            if let Ok(d) = chrono::NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
                let ms = d.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis();
                return (MIN_RESET_TS_MS..=MAX_RESET_TS_MS)
                    .contains(&ms)
                    .then_some(ms);
            }
            None
        }
        Value::Number(n) => {
            let raw = n.as_i64()?;
            let ms = if raw >= 100_000_000_000 {
                raw
            } else if raw >= 1_000_000_000 {
                raw.checked_mul(1_000)?
            } else {
                return None;
            };
            (MIN_RESET_TS_MS..=MAX_RESET_TS_MS)
                .contains(&ms)
                .then_some(ms)
        }
        _ => None,
    }
}

fn feed_client() -> Result<reqwest::Client> {
    crate::credentials::ensure_tls_provider();
    Ok(reqwest::Client::builder()
        .https_only(true)
        .min_tls_version(reqwest::tls::Version::TLS_1_2)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(8))
        .user_agent(concat!(
            "Trogdor/",
            env!("CARGO_PKG_VERSION"),
            " (reset-tracker)"
        ))
        .build()?)
}

async fn fetch_json_bounded(client: &reqwest::Client, url: &str) -> Result<Value> {
    let mut r = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .with_context(|| format!("Reset tracker request failed for {url}"))?;
    ensure!(
        r.status().is_success(),
        "Reset tracker returned HTTP {}",
        r.status().as_u16()
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = r.chunk().await? {
        ensure!(
            bytes.len() + chunk.len() <= MAX_FEED_BYTES,
            "Reset tracker response exceeded size limit."
        );
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).context("Reset tracker JSON was invalid.")
}

/// Parse `https://claude-resets.com/data/resets.json` into normalized events across all 4 providers.
pub fn parse_claude_resets_feed(data: &Value) -> Result<Vec<GlobalResetEvent>> {
    let providers = data
        .get("providers")
        .and_then(Value::as_object)
        .context("Missing providers object in resets.json.")?;
    let mut out = Vec::new();
    for (key, entry) in providers {
        let Some(provider) = ResetProvider::parse(key) else {
            continue;
        };
        let Some(events) = entry.get("events").and_then(Value::as_array) else {
            continue;
        };
        for ev in events.iter().take(200) {
            let Some(ts) = ev.get("date").and_then(parse_ts_ms) else {
                continue;
            };
            let kind_str = ev.get("kind").and_then(Value::as_str).unwrap_or("reset");
            let kind = if kind_str.eq_ignore_ascii_case("banked") {
                ResetKind::Banked
            } else if kind_str.eq_ignore_ascii_case("reset") {
                ResetKind::Global
            } else {
                continue;
            };
            let id = ev
                .get("id")
                .and_then(Value::as_str)
                .map(|s| clean_text(s, 64))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("{}-{ts}", provider.as_str()));
            let scope = ev
                .get("scope")
                .and_then(Value::as_str)
                .map(|s| clean_text(s, 48))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "all".into());
            let note = ev
                .get("note")
                .and_then(Value::as_str)
                .map(|s| clean_text(s, 180))
                .unwrap_or_default();
            let usable_until_ms = ev
                .get("usableUntil")
                .or_else(|| ev.get("usable_until"))
                .and_then(parse_ts_ms);
            let url = ev
                .get("url")
                .and_then(Value::as_str)
                .and_then(clean_https_url);
            out.push(GlobalResetEvent {
                id,
                provider,
                occurred_at_ms: ts,
                kind,
                scope,
                note,
                usable_until_ms,
                source_label: "claude-resets.com".into(),
                url,
            });
        }
    }
    Ok(out)
}

/// Parse `https://claude-resets.com/data/summary.json` for active Claude banked resets (`usableUntil`).
pub fn parse_claude_summary_banked(data: &Value) -> Vec<GlobalResetEvent> {
    let Some(arr) = data.get("bankedResets").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr.iter().take(32) {
        let Some(ts) = item.get("date").and_then(parse_ts_ms) else {
            continue;
        };
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .map(|s| clean_text(s, 64))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("claude-banked-{ts}"));
        let scope = item
            .get("scope")
            .and_then(Value::as_str)
            .map(|s| clean_text(s, 48))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "paid plans".into());
        let usable_until_ms = item.get("usableUntil").and_then(parse_ts_ms);
        let url = item
            .get("url")
            .and_then(Value::as_str)
            .and_then(clean_https_url);
        out.push(GlobalResetEvent {
            id,
            provider: ResetProvider::Claude,
            occurred_at_ms: ts,
            kind: ResetKind::Banked,
            scope,
            note: "Banked free reset credit".into(),
            usable_until_ms,
            source_label: "claude-resets.com".into(),
            url,
        });
    }
    out
}

/// Parse `https://codex-reset.com/api/forecast`.
pub fn parse_codex_forecast(data: &Value, now_ms: i64) -> Result<ExternalCodexForecast> {
    ensure!(data.is_object(), "Invalid codex-reset forecast.");
    let probs = data
        .get("probabilities")
        .and_then(Value::as_object)
        .context("Missing probabilities in codex-reset forecast.")?;
    let pct = |key: &str, fallback: &str| -> Option<u8> {
        probs
            .get(key)
            .and_then(Value::as_u64)
            .or_else(|| {
                probs
                    .get(fallback)
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite() && (0.0..=1.0).contains(v))
                    .map(|v| (v * 100.0).round() as u64)
            })
            .map(|v| v.min(99) as u8)
    };
    let prob_24h_pct = pct("rounded_24h", "raw_24h").context("Missing 24h probability.")?;
    let prob_48h_pct = pct("rounded_48h", "raw_48h").context("Missing 48h probability.")?;
    let updated_at_ms = data
        .get("updated_at")
        .and_then(parse_ts_ms)
        .unwrap_or(now_ms);
    let cadence = data.get("cadence");
    let recent_median_days = cadence
        .and_then(|c| c.get("recent_median_days"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0 && *v <= 365.0);
    let weighted_mean_days = cadence
        .and_then(|c| c.get("weighted_mean_days"))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0 && *v <= 365.0);
    let accelerating = cadence
        .and_then(|c| c.get("accelerating"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let confidence = data
        .get("confidence")
        .and_then(Value::as_str)
        .map(|s| clean_text(s, 24))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "medium".into());
    let typical_window_utc = data
        .get("time_window")
        .and_then(|w| w.get("label"))
        .and_then(Value::as_str)
        .map(|s| {
            let tz = data["time_window"]["timezone"].as_str().unwrap_or("UTC");
            clean_text(&format!("{s} {tz}"), 40)
        })
        .filter(|s| !s.is_empty());
    let last_reset_at_ms = data.get("last_reset_at").and_then(parse_ts_ms);
    Ok(ExternalCodexForecast {
        updated_at_ms,
        prob_24h_pct,
        prob_48h_pct,
        recent_median_days,
        weighted_mean_days,
        accelerating,
        confidence,
        typical_window_utc,
        last_reset_at_ms,
    })
}

/// Parse `https://codex-reset.com/api/timeline`.
pub fn parse_codex_timeline(data: &Value) -> Result<Vec<GlobalResetEvent>> {
    let events = data
        .get("events")
        .and_then(Value::as_array)
        .context("Missing events array in codex-reset timeline.")?;
    let mut out = Vec::new();
    for ev in events.iter().take(120) {
        let group = ev.get("group").and_then(Value::as_str).unwrap_or("");
        let kind_raw = ev.get("type").and_then(Value::as_str).unwrap_or("");
        let banked = ev
            .get("banked_grant")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if group != "reset" && kind_raw != "reset" && !banked {
            continue;
        }
        let ts = ev
            .get("announced_at")
            .or_else(|| ev.get("observed_at"))
            .or_else(|| ev.get("date"))
            .and_then(parse_ts_ms);
        let Some(ts) = ts else {
            continue;
        };
        let id = ev
            .get("id")
            .and_then(Value::as_str)
            .map(|s| clean_text(s, 64))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("codex-{ts}"));
        let scope = ev
            .get("scope")
            .and_then(Value::as_str)
            .map(|s| clean_text(s, 48))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "global".into());
        let note = ev
            .get("summary")
            .and_then(Value::as_str)
            .map(|s| clean_text(s, 180))
            .unwrap_or_default();
        let url = ev
            .get("url")
            .and_then(Value::as_str)
            .and_then(clean_https_url);
        out.push(GlobalResetEvent {
            id,
            provider: ResetProvider::Codex,
            occurred_at_ms: ts,
            kind: if banked {
                ResetKind::Banked
            } else {
                ResetKind::Global
            },
            scope,
            note,
            usable_until_ms: None,
            source_label: "codex-reset.com".into(),
            url,
        });
    }
    Ok(out)
}

fn merge_events(target: &mut Vec<GlobalResetEvent>, incoming: Vec<GlobalResetEvent>) {
    for ev in incoming {
        if let Some(existing) = target.iter_mut().find(|e| {
            e.id == ev.id
                || (e.provider == ev.provider
                    && e.kind == ev.kind
                    && (e.occurred_at_ms - ev.occurred_at_ms).abs() <= 6 * 3_600_000)
        }) {
            if existing.usable_until_ms.is_none() && ev.usable_until_ms.is_some() {
                existing.usable_until_ms = ev.usable_until_ms;
            }
            if existing.note.is_empty() && !ev.note.is_empty() {
                existing.note = ev.note;
            }
            if existing.url.is_none() && ev.url.is_some() {
                existing.url = ev.url;
            }
        } else {
            target.push(ev);
        }
    }
    target.sort_by_key(|a| std::cmp::Reverse(a.occurred_at_ms));
    target.truncate(MAX_EVENTS_PER_PROVIDER);
}

/// Fetch all public reset tracker feeds concurrently and merge into a validated cache snapshot.
pub async fn fetch_all_trackers(now_ms: i64) -> ResetTrackerCache {
    let mut cache = ResetTrackerCache {
        fetched_at_ms: now_ms,
        ..Default::default()
    };
    let Ok(client) = feed_client() else {
        cache
            .source_errors
            .push("Could not initialize HTTPS client for reset trackers.".into());
        return cache;
    };

    let (resets_res, summary_res, codex_fc_res, codex_tl_res) = tokio::join!(
        fetch_json_bounded(&client, CLAUDE_RESETS_JSON),
        fetch_json_bounded(&client, CLAUDE_SUMMARY_JSON),
        fetch_json_bounded(&client, CODEX_FORECAST_JSON),
        fetch_json_bounded(&client, CODEX_TIMELINE_JSON),
    );

    let mut by_provider: BTreeMap<ResetProvider, Vec<GlobalResetEvent>> = BTreeMap::new();

    match resets_res.and_then(|v| parse_claude_resets_feed(&v)) {
        Ok(events) => {
            for ev in events {
                by_provider.entry(ev.provider).or_default().push(ev);
            }
        }
        Err(_) => cache
            .source_errors
            .push("claude-resets.com feed temporarily unavailable.".into()),
    }

    if let Ok(summary_val) = summary_res {
        let banked = parse_claude_summary_banked(&summary_val);
        merge_events(
            by_provider.entry(ResetProvider::Claude).or_default(),
            banked,
        );
    }

    match codex_tl_res.and_then(|v| parse_codex_timeline(&v)) {
        Ok(events) => {
            merge_events(by_provider.entry(ResetProvider::Codex).or_default(), events);
        }
        Err(_) => cache
            .source_errors
            .push("codex-reset.com timeline temporarily unavailable.".into()),
    }

    match codex_fc_res.and_then(|v| parse_codex_forecast(&v, now_ms)) {
        Ok(fc) => cache.codex_live_forecast = Some(fc),
        Err(_) => cache
            .source_errors
            .push("codex-reset.com live forecast temporarily unavailable.".into()),
    }

    for (provider, mut evs) in by_provider {
        let mut deduped = Vec::new();
        merge_events(&mut deduped, std::mem::take(&mut evs));
        cache.events.insert(provider.as_str().into(), deduped);
    }

    cache
}

/// Compute cadence, trend, and 24h/48h reset probabilities for all 4 providers.
pub fn compute_forecasts(cache: &ResetTrackerCache, now_ms: i64) -> Vec<ProviderResetForecast> {
    ResetProvider::ALL
        .into_iter()
        .map(|p| compute_provider_forecast(p, cache, now_ms))
        .collect()
}

pub fn compute_provider_forecast(
    provider: ResetProvider,
    cache: &ResetTrackerCache,
    now_ms: i64,
) -> ProviderResetForecast {
    let events = cache.provider_events(provider);
    let banked_count = events
        .iter()
        .filter(|e| e.kind == ResetKind::Banked)
        .count();
    let active_banked_until_ms = events
        .iter()
        .filter(|e| e.kind == ResetKind::Banked)
        .filter_map(|e| e.usable_until_ms)
        .filter(|&until| until > now_ms)
        .max();

    // Cluster chronological reset timestamps (collapse announcements within 18h into one wave).
    let mut wave_times: Vec<i64> = events.iter().map(|e| e.occurred_at_ms).collect();
    wave_times.sort_unstable();
    let mut waves: Vec<i64> = Vec::new();
    for ts in wave_times {
        if waves
            .last()
            .is_none_or(|&prev| ts.saturating_sub(prev) >= 18 * 3_600_000)
        {
            waves.push(ts);
        }
    }

    let mut last_reset_at_ms = waves.last().copied();
    let mut gaps_days: Vec<f64> = waves
        .windows(2)
        .map(|w| (w[1] - w[0]) as f64 / DAY_MS)
        .filter(|&d| d.is_finite() && (0.5..=365.0).contains(&d))
        .collect();

    let recent_median_days = if gaps_days.len() >= 2 {
        let start = gaps_days.len().saturating_sub(5);
        let mut slice = gaps_days[start..].to_vec();
        slice.sort_by(f64::total_cmp);
        let mid = slice.len() / 2;
        if slice.len() % 2 == 1 {
            Some(slice[mid])
        } else {
            Some((slice[mid - 1] + slice[mid]) * 0.5)
        }
    } else {
        gaps_days.last().copied()
    };

    let weighted_mean_days = if !gaps_days.is_empty() {
        let mut w_sum = 0.0;
        let mut v_sum = 0.0;
        let mut weight = 1.0;
        for &g in gaps_days.iter().rev() {
            v_sum += g * weight;
            w_sum += weight;
            weight *= 0.72;
        }
        (w_sum > 0.0).then_some(v_sum / w_sum)
    } else {
        None
    };

    // For Codex, prefer codex-reset.com's fresh live model when available (< 12h old).
    let live_codex = (provider == ResetProvider::Codex)
        .then_some(cache.codex_live_forecast.as_ref())
        .flatten()
        .filter(|fc| now_ms.saturating_sub(fc.updated_at_ms) <= 12 * 3_600_000);

    if let Some(fc) = live_codex
        && let Some(ts) = fc.last_reset_at_ms
        && last_reset_at_ms.is_none_or(|cur| ts > cur)
    {
        last_reset_at_ms = Some(ts);
    }

    let days_since_last = last_reset_at_ms.map(|ts| ((now_ms - ts).max(0) as f64) / DAY_MS);

    let eff_median = live_codex
        .and_then(|fc| fc.recent_median_days)
        .or(recent_median_days);
    let eff_weighted = live_codex
        .and_then(|fc| fc.weighted_mean_days)
        .or(weighted_mean_days);

    let (prob_24h_pct, prob_48h_pct, trend, confidence, typical_window_utc, model_source) =
        if let Some(fc) = live_codex {
            let trend = if let (Some(age), Some(med)) = (days_since_last, eff_median)
                && age >= med * 1.15
            {
                ResetTrend::Overdue
            } else if fc.accelerating {
                ResetTrend::Accelerating
            } else {
                ResetTrend::Steady
            };
            (
                fc.prob_24h_pct,
                fc.prob_48h_pct,
                trend,
                fc.confidence.clone(),
                fc.typical_window_utc.clone(),
                "codex-reset.com live model".into(),
            )
        } else if let (Some(age), Some(cadence)) = (days_since_last, eff_median.or(eff_weighted)) {
            // Smooth Weibull (k=1.35) conditional hazard over next 1d / 2d windows, bounded [2%, 85%].
            let scale = cadence.max(1.5);
            let k = 1.35_f64;
            let hazard = |horizon: f64| -> u8 {
                let h0 = (age / scale).powf(k);
                let h1 = ((age + horizon) / scale).powf(k);
                let p = 1.0 - (-(h1 - h0).max(0.0)).exp();
                ((p * 100.0).round() as i64).clamp(2, 85) as u8
            };
            let p24 = hazard(1.0);
            let p48 = hazard(2.0).max(p24);
            let trend = if age >= scale * 1.15 {
                ResetTrend::Overdue
            } else if let (Some(med), Some(wmean)) = (eff_median, eff_weighted)
                && med < wmean * 0.78
            {
                ResetTrend::Accelerating
            } else if gaps_days.len() < 3 {
                ResetTrend::Sparse
            } else {
                ResetTrend::Steady
            };
            let conf = if gaps_days.len() >= 8 {
                "medium"
            } else {
                "low"
            };
            (
                p24,
                p48,
                trend,
                conf.into(),
                None,
                "Trogdor cadence model".into(),
            )
        } else {
            (
                0,
                0,
                ResetTrend::Sparse,
                "low".into(),
                None,
                "Insufficient history".into(),
            )
        };

    let predicted_next_at_ms = match (last_reset_at_ms, eff_median.or(eff_weighted)) {
        (Some(last), Some(cadence)) => {
            let est = last.saturating_add((cadence * DAY_MS).round() as i64);
            Some(est.max(now_ms + 3_600_000))
        }
        _ => None,
    };

    gaps_days.clear();
    ProviderResetForecast {
        provider,
        last_reset_at_ms,
        days_since_last,
        total_events: events.len(),
        banked_count,
        active_banked_until_ms,
        recent_median_days: eff_median,
        weighted_mean_days: eff_weighted,
        trend,
        prob_24h_pct,
        prob_48h_pct,
        predicted_next_at_ms,
        typical_window_utc,
        confidence,
        model_source,
        recent_events: events.iter().take(12).cloned().collect(),
    }
}

/// Evaluate Reset Predictor recommendations across all user accounts using live personal reset
/// windows, banked credits, and provider global reset forecasts.
pub fn evaluate_reset_predictor(
    accounts: &[AccountResetInput],
    forecasts: &[ProviderResetForecast],
    now_ms: i64,
) -> Vec<ResetPredictorSignal> {
    let mut signals = Vec::new();
    for acc in accounts {
        let forecast = forecasts.iter().find(|f| f.provider == acc.provider);
        let non_local: Vec<&Limit> = acc
            .limits
            .iter()
            .filter(|l| {
                !l.local_budget && l.used_pct.is_finite() && (0.0..=100.0).contains(&l.used_pct)
            })
            .collect();
        let Some(peak_used) = non_local.iter().map(|l| l.used_pct).reduce(f64::max) else {
            continue;
        };
        let unused = (100.0 - peak_used).clamp(0.0, 100.0);

        // Soonest upcoming personal window reset timestamp (> now_ms).
        let soonest_personal = non_local
            .iter()
            .filter_map(|l| l.reset_at.filter(|&r| r > now_ms).map(|r| (r, l)))
            .min_by_key(|(r, _)| *r);
        let next_personal_reset_ms = soonest_personal.map(|(r, _)| r);
        let personal_window_label = soonest_personal.map(|(_, l)| l.label.clone());
        let hours_to_personal = next_personal_reset_ms.map(|r| (r - now_ms) as f64 / 3_600_000.0);

        let prob_48h = forecast.map_or(0, |f| f.prob_48h_pct);
        let prob_24h = forecast.map_or(0, |f| f.prob_24h_pct);
        let trend_overdue = forecast.is_some_and(|f| f.trend == ResetTrend::Overdue);
        let banked_credits = acc
            .reset_credits
            .as_ref()
            .map_or(0, |rc| rc.available_count);
        let provider_banked_active =
            forecast.is_some_and(|f| f.active_banked_until_ms.is_some_and(|u| u > now_ms));

        // 1. HarvestBeforeReset: low utilization (lots of unused quota) + imminent personal OR global reset.
        let personal_imminent = hours_to_personal.is_some_and(|h| h <= 24.0);
        let global_imminent = prob_48h >= 35 || trend_overdue;
        if peak_used <= 60.0 && unused >= 40.0 && (personal_imminent || global_imminent) {
            let reason = match (hours_to_personal, global_imminent) {
                (Some(h), true) if h <= 24.0 => format!(
                    "Personal window resets in {:.1}h AND {} global reset forecast is {}% in 48h — {:.0}% headroom expires unused.",
                    h,
                    acc.provider.display_name(),
                    prob_48h,
                    unused
                ),
                (Some(h), _) if h <= 24.0 => format!(
                    "{} resets in {:.1}h with {:.0}% unused headroom — use this account first so quota isn't wasted.",
                    personal_window_label.as_deref().unwrap_or("Allowance"),
                    h,
                    unused
                ),
                _ => format!(
                    "{} global reset forecast is {}% within 48h ({}) — {:.0}% unused quota here can be burned ahead of the wave.",
                    acc.provider.display_name(),
                    prob_48h,
                    forecast.map_or("elevated", |f| f.trend.label()),
                    unused
                ),
            };
            let urgency = hours_to_personal
                .filter(|&h| h <= 24.0)
                .map_or(0.0, |h| (24.0 - h) * 2.0)
                + f64::from(prob_48h) * 0.6
                + unused * 0.5;
            signals.push(ResetPredictorSignal {
                account_key: acc.account_key.clone(),
                label: acc.label.clone(),
                provider: acc.provider,
                kind: PredictorKind::HarvestBeforeReset,
                is_active_default: acc.is_active_default,
                has_fresh_quota: acc.has_fresh_quota,
                peak_used_pct: peak_used,
                unused_headroom_pct: unused,
                next_personal_reset_ms,
                personal_window_label,
                provider_prob_48h_pct: prob_48h,
                banked_credits,
                headline: format!("Burn before reset · {:.0}% unused", unused),
                detail: reason,
                priority_score: urgency,
            });
            continue;
        }

        // 2. RedeemBankedReset: high utilization (low remaining headroom) + available banked reset.
        if peak_used >= 75.0 && (banked_credits > 0 || provider_banked_active) {
            let detail = if banked_credits > 0 {
                format!(
                    "At {:.0}% used with {} banked reset credit{} available on this account.",
                    peak_used,
                    banked_credits,
                    if banked_credits == 1 { "" } else { "s" }
                )
            } else {
                format!(
                    "At {:.0}% used — {} has an active banked free reset redemption window open.",
                    peak_used,
                    acc.provider.display_name()
                )
            };
            signals.push(ResetPredictorSignal {
                account_key: acc.account_key.clone(),
                label: acc.label.clone(),
                provider: acc.provider,
                kind: PredictorKind::RedeemBankedReset,
                is_active_default: acc.is_active_default,
                has_fresh_quota: acc.has_fresh_quota,
                peak_used_pct: peak_used,
                unused_headroom_pct: unused,
                next_personal_reset_ms,
                personal_window_label,
                provider_prob_48h_pct: prob_48h,
                banked_credits,
                headline: if banked_credits > 0 {
                    format!(
                        "{} banked reset ready · {:.0}% used",
                        banked_credits, peak_used
                    )
                } else {
                    format!("Free banked reset open · {:.0}% used", peak_used)
                },
                detail,
                priority_score: 70.0 + peak_used * 0.3,
            });
            continue;
        }

        // 3. ResetReliefSoon: depleted/near-limit account with personal reset <= 6h or high 24h global forecast.
        if peak_used >= 80.0
            && (hours_to_personal.is_some_and(|h| h <= 6.0) || prob_24h >= 35 || trend_overdue)
        {
            let detail = if let Some(h) = hours_to_personal.filter(|&h| h <= 6.0) {
                format!(
                    "At {:.0}% used — {} resets in {:.1}h. Trogdor will recheck automatically when it clears.",
                    peak_used,
                    personal_window_label.as_deref().unwrap_or("Allowance"),
                    h
                )
            } else {
                format!(
                    "At {:.0}% used — {} global reset chance is {}% in 24h ({}% in 48h).",
                    peak_used,
                    acc.provider.display_name(),
                    prob_24h,
                    prob_48h
                )
            };
            signals.push(ResetPredictorSignal {
                account_key: acc.account_key.clone(),
                label: acc.label.clone(),
                provider: acc.provider,
                kind: PredictorKind::ResetReliefSoon,
                is_active_default: acc.is_active_default,
                has_fresh_quota: acc.has_fresh_quota,
                peak_used_pct: peak_used,
                unused_headroom_pct: unused,
                next_personal_reset_ms,
                personal_window_label,
                provider_prob_48h_pct: prob_48h,
                banked_credits,
                headline: format!("Reset relief soon · {:.0}% used", peak_used),
                detail,
                priority_score: 50.0 + peak_used * 0.25,
            });
        }
    }

    signals.sort_by(|a, b| {
        b.priority_score
            .total_cmp(&a.priority_score)
            .then_with(|| a.account_key.cmp(&b.account_key))
    });
    signals
}

/// Deterministic offline demo fixture for `--demo` / `--capture` runs (zero network calls).
pub fn demo_cache(now_ms: i64) -> ResetTrackerCache {
    let day = 86_400_000_i64;
    let mut events: BTreeMap<String, Vec<GlobalResetEvent>> = BTreeMap::new();
    events.insert(
        "claude".into(),
        vec![
            GlobalResetEvent {
                id: "demo-claude-3".into(),
                provider: ResetProvider::Claude,
                occurred_at_ms: now_ms - 5 * day,
                kind: ResetKind::Banked,
                scope: "Pro, Max, Ultra + Team".into(),
                note: "Banked free reset credit issued to paid plans.".into(),
                usable_until_ms: Some(now_ms + 7 * day),
                source_label: "claude-resets.com".into(),
                url: Some(CLAUDE_RESETS_URL.into()),
            },
            GlobalResetEvent {
                id: "demo-claude-2".into(),
                provider: ResetProvider::Claude,
                occurred_at_ms: now_ms - 14 * day,
                kind: ResetKind::Global,
                scope: "all".into(),
                note: "Global 5-hour and weekly quota reset after billing bug fix.".into(),
                usable_until_ms: None,
                source_label: "claude-resets.com".into(),
                url: Some(CLAUDE_RESETS_URL.into()),
            },
            GlobalResetEvent {
                id: "demo-claude-1".into(),
                provider: ResetProvider::Claude,
                occurred_at_ms: now_ms - 25 * day,
                kind: ResetKind::Global,
                scope: "all".into(),
                note: "Global usage reset for all Claude Code subscribers.".into(),
                usable_until_ms: None,
                source_label: "claude-resets.com".into(),
                url: Some(CLAUDE_RESETS_URL.into()),
            },
        ],
    );
    events.insert(
        "codex".into(),
        vec![
            GlobalResetEvent {
                id: "demo-codex-3".into(),
                provider: ResetProvider::Codex,
                occurred_at_ms: now_ms - day,
                kind: ResetKind::Global,
                scope: "global".into(),
                note: "Global Codex weekly allowance reset.".into(),
                usable_until_ms: None,
                source_label: "codex-reset.com".into(),
                url: Some(CODEX_RESET_URL.into()),
            },
            GlobalResetEvent {
                id: "demo-codex-2".into(),
                provider: ResetProvider::Codex,
                occurred_at_ms: now_ms - 4 * day,
                kind: ResetKind::Global,
                scope: "global".into(),
                note: "Bonus Codex rate-limit reset.".into(),
                usable_until_ms: None,
                source_label: "codex-reset.com".into(),
                url: Some(CODEX_RESET_URL.into()),
            },
        ],
    );
    events.insert(
        "antigravity".into(),
        vec![
            GlobalResetEvent {
                id: "demo-agy-3".into(),
                provider: ResetProvider::Antigravity,
                occurred_at_ms: now_ms - 2 * day,
                kind: ResetKind::Global,
                scope: "all".into(),
                note: "Antigravity Gemini weekly quota wave reset.".into(),
                usable_until_ms: None,
                source_label: "antigravityreset.com".into(),
                url: Some(ANTIGRAVITY_RESET_URL.into()),
            },
            GlobalResetEvent {
                id: "demo-agy-2".into(),
                provider: ResetProvider::Antigravity,
                occurred_at_ms: now_ms - 7 * day,
                kind: ResetKind::Global,
                scope: "all".into(),
                note: "Global Antigravity quota refresh.".into(),
                usable_until_ms: None,
                source_label: "antigravityreset.com".into(),
                url: Some(ANTIGRAVITY_RESET_URL.into()),
            },
            GlobalResetEvent {
                id: "demo-agy-1".into(),
                provider: ResetProvider::Antigravity,
                occurred_at_ms: now_ms - 13 * day,
                kind: ResetKind::Global,
                scope: "all".into(),
                note: "Antigravity quota reset.".into(),
                usable_until_ms: None,
                source_label: "antigravityreset.com".into(),
                url: Some(ANTIGRAVITY_RESET_URL.into()),
            },
        ],
    );
    events.insert(
        "grok".into(),
        vec![
            GlobalResetEvent {
                id: "demo-grok-2".into(),
                provider: ResetProvider::Grok,
                occurred_at_ms: now_ms - 8 * day,
                kind: ResetKind::Global,
                scope: "all".into(),
                note: "Grok usage quota reset.".into(),
                usable_until_ms: None,
                source_label: "costgoat.com/resets".into(),
                url: Some(COSTGOAT_RESETS_URL.into()),
            },
            GlobalResetEvent {
                id: "demo-grok-1".into(),
                provider: ResetProvider::Grok,
                occurred_at_ms: now_ms - 18 * day,
                kind: ResetKind::Global,
                scope: "all".into(),
                note: "Grok bonus reset.".into(),
                usable_until_ms: None,
                source_label: "costgoat.com/resets".into(),
                url: Some(COSTGOAT_RESETS_URL.into()),
            },
        ],
    );
    ResetTrackerCache {
        fetched_at_ms: now_ms,
        events,
        codex_live_forecast: Some(ExternalCodexForecast {
            updated_at_ms: now_ms,
            prob_24h_pct: 22,
            prob_48h_pct: 46,
            recent_median_days: Some(2.4),
            weighted_mean_days: Some(6.8),
            accelerating: true,
            confidence: "medium".into(),
            typical_window_utc: Some("3 AM - 6 AM UTC".into()),
            last_reset_at_ms: Some(now_ms - day),
        }),
        source_errors: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_multi_provider_feed_and_sanitizes_hostile_strings() {
        let payload = json!({
            "providers": {
                "claude": {
                    "events": [
                        {
                            "id": "c1\u{202e}",
                            "date": "2026-11-10T21:59:58Z",
                            "kind": "banked",
                            "scope": "Pro, Max\n\t",
                            "note": "Free reset\u{0007} for paid plans",
                            "usableUntil": "2026-12-10T22:00:00Z",
                            "url": "https://x.com/ClaudeDevs/status/1"
                        },
                        {
                            "id": "bad-http",
                            "date": "2026-11-01T00:00:00Z",
                            "kind": "reset",
                            "url": "http://evil.example/leak"
                        }
                    ]
                },
                "gemini": {
                    "events": [
                        {"id": "g1", "date": "2026-12-01T06:19:52Z", "kind": "reset", "note": "Antigravity reset"}
                    ]
                },
                "grok": {
                    "events": [
                        {"id": "x1", "date": "2026-11-09T19:17:20Z", "kind": "reset", "note": "Grok reset"}
                    ]
                }
            }
        });
        let parsed = parse_claude_resets_feed(&payload).unwrap();
        assert_eq!(parsed.len(), 4);
        let c1 = parsed.iter().find(|e| e.id == "c1").unwrap();
        assert_eq!(c1.provider, ResetProvider::Claude);
        assert_eq!(c1.kind, ResetKind::Banked);
        assert_eq!(c1.scope, "Pro, Max");
        assert_eq!(c1.note, "Free reset for paid plans");
        assert!(c1.usable_until_ms.is_some());
        assert_eq!(c1.url.as_deref(), Some("https://x.com/ClaudeDevs/status/1"));
        // Non-HTTPS URLs must be dropped.
        let bad = parsed.iter().find(|e| e.id == "bad-http").unwrap();
        assert!(bad.url.is_none());
        // Gemini/Antigravity maps cleanly to ResetProvider::Antigravity.
        assert!(
            parsed
                .iter()
                .any(|e| e.provider == ResetProvider::Antigravity)
        );
        assert!(parsed.iter().any(|e| e.provider == ResetProvider::Grok));
    }

    #[test]
    fn parses_codex_forecast_and_timeline_safely() {
        let now = 1_796_360_000_000_i64;
        let fc = parse_codex_forecast(
            &json!({
                "updated_at": "2026-12-04T04:52:49.223Z",
                "probabilities": {"rounded_24h": 18, "rounded_48h": 41},
                "confidence": "medium",
                "last_reset_at": "2026-12-03T07:27:55.000Z",
                "time_window": {"label": "3 AM - 6 AM", "timezone": "UTC"},
                "cadence": {"recent_median_days": 2.4, "weighted_mean_days": 7.0, "accelerating": true}
            }),
            now,
        )
        .unwrap();
        assert_eq!(fc.prob_24h_pct, 18);
        assert_eq!(fc.prob_48h_pct, 41);
        assert!(fc.accelerating);
        assert_eq!(fc.typical_window_utc.as_deref(), Some("3 AM - 6 AM UTC"));

        let tl = parse_codex_timeline(&json!({
            "events": [
                {"id": "t1", "group": "reset", "type": "reset", "announced_at": "2026-12-03T07:27:55Z", "scope": "global", "summary": "All done"},
                {"id": "t2", "group": "noise", "type": "note", "announced_at": "2026-12-03T08:00:00Z"}
            ]
        }))
        .unwrap();
        assert_eq!(tl.len(), 1);
        assert_eq!(tl[0].provider, ResetProvider::Codex);
    }

    #[test]
    fn predictor_flags_harvest_for_low_usage_and_banked_for_depleted() {
        let now = 1_796_360_000_000_i64;
        let cache = demo_cache(now);
        let forecasts = compute_forecasts(&cache, now);
        let accounts = vec![
            AccountResetInput {
                account_key: "crew:antigravity:drestablet".into(),
                label: "Antigravity · drestablet".into(),
                provider: ResetProvider::Antigravity,
                is_active_default: false,
                has_fresh_quota: true,
                limits: vec![Limit {
                    label: "Gemini Models · Weekly Limit".into(),
                    used_pct: 12.0,
                    reset_at: Some(now + 4 * 3_600_000),
                    observed_at: now,
                    local_budget: false,
                    unconfirmed: false,
                }],
                reset_credits: None,
            },
            AccountResetInput {
                account_key: "crew:codex:local".into(),
                label: "Codex · local".into(),
                provider: ResetProvider::Codex,
                is_active_default: true,
                has_fresh_quota: true,
                limits: vec![Limit {
                    label: "Weekly allowance".into(),
                    used_pct: 91.0,
                    reset_at: Some(now + 48 * 3_600_000),
                    observed_at: now,
                    local_budget: false,
                    unconfirmed: false,
                }],
                reset_credits: Some(ResetCredits {
                    available_count: 1,
                    items: vec![],
                }),
            },
        ];
        let signals = evaluate_reset_predictor(&accounts, &forecasts, now);
        assert!(signals.iter().any(|s| {
            s.account_key == "crew:antigravity:drestablet"
                && s.kind == PredictorKind::HarvestBeforeReset
                && s.unused_headroom_pct >= 80.0
        }));
        assert!(signals.iter().any(|s| {
            s.account_key == "crew:codex:local"
                && s.kind == PredictorKind::RedeemBankedReset
                && s.banked_credits == 1
        }));
    }
}
