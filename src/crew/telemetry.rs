//! Crew's versioned, zero-secret ledger cache. The ledger is already a private read-only copy.
use super::*;
use crate::analytics::{ModelUsage, Tokens};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Observation {
    harness: String,
    profile_id: String,
    data_source: String,
    quota_status: String,
    quota_observed_at_ms: Option<i64>,
    plan_type: Option<String>,
    vendor_unit_summary: Option<String>,
    vendor_limits: Vec<Window>,
    tokens_1m: u64,
    tokens_prev_1m: u64,
    tokens_1h: u64,
    tokens_prev_1h: u64,
    tokens_5h: u64,
    tokens_prev_5h: u64,
    tokens_24h: u64,
    tokens_prev_24h: u64,
    tokens_7d: u64,
    daily_burn_7d: Vec<u64>,
    minute_burn_1h: Vec<u64>,
    five_hour_analysis: Analysis,
    burn_tokens_per_sec: f64,
    burn_velocity_tokens_per_min: f64,
    est_api_value_7d_usd: f64,
    last_activity_at_ms: Option<i64>,
    observed_at_ms: i64,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Window {
    group: String,
    window_label: String,
    used_pct: f64,
    reset_at_ms: Option<i64>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Analysis {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    reasoning: u64,
    turns: usize,
    sessions: usize,
    estimated_api_usd: f64,
    cache_savings_usd: f64,
    models: Vec<ModelUsage>,
}

impl Observation {
    fn validate(&self, id: &str, harness: &str, at: i64, now: i64) -> Result<()> {
        ensure!(
            self.profile_id == id
                && self.harness == harness
                && identifier(id)
                && HARNESSES.contains(&harness),
            "Mismatched telemetry identity"
        );
        ensure!(
            self.observed_at_ms == at && at > 0 && at <= now.saturating_add(5_000),
            "Invalid observation time"
        );
        ensure!(
            self.quota_observed_at_ms.is_none_or(|t| t > 0 && t <= at)
                && self.last_activity_at_ms.is_none_or(|t| t > 0 && t <= at),
            "Invalid source time"
        );
        ensure!(
            [
                "fresh",
                "stale",
                "unavailable",
                "unsupported",
                "cli_missing",
                "pending",
                "auth_required",
                "not_applicable"
            ]
            .contains(&self.quota_status.as_str()),
            "Unknown quota status"
        );
        ensure!(
            self.quota_status != "fresh"
                || (self.quota_observed_at_ms.is_some() && !self.vendor_limits.is_empty()),
            "Fresh quota requires an observation timestamp and vendor limits"
        );
        ensure!(
            self.daily_burn_7d.len() == 7
                && self.minute_burn_1h.len() == 60
                && self.vendor_limits.len() <= 64
                && self.five_hour_analysis.models.len() <= 100,
            "Unbounded telemetry arrays"
        );
        ensure!(
            self.data_source.len() <= 80
                && self.plan_type.as_ref().is_none_or(|s| s.len() <= 160)
                && self
                    .vendor_unit_summary
                    .as_ref()
                    .is_none_or(|s| s.len() <= 512),
            "Unbounded telemetry labels"
        );
        for window in &self.vendor_limits {
            ensure!(
                window.group.len() <= 160
                    && window.window_label.len() <= 160
                    && window.used_pct.is_finite()
                    && (0.0..=100.).contains(&window.used_pct)
                    && window.reset_at_ms.is_none_or(|t| t >= 0),
                "Invalid quota window"
            );
        }
        for model in &self.five_hour_analysis.models {
            ensure!(
                !model.model.is_empty() && model.model.len() <= 256,
                "Invalid model label"
            );
        }
        for n in [
            self.burn_tokens_per_sec,
            self.burn_velocity_tokens_per_min,
            self.est_api_value_7d_usd,
            self.five_hour_analysis.estimated_api_usd,
            self.five_hour_analysis.cache_savings_usd,
        ] {
            ensure!(
                n.is_finite() && (0.0..=1e18).contains(&n),
                "Invalid analysis number"
            );
        }
        Ok(())
    }

    fn metrics(&self) -> Metrics {
        let a = &self.five_hour_analysis;
        let comp = Tokens {
            input: a.input,
            output: a.output,
            cache_read: a.cache_read,
            cache_write: a.cache_write,
            reasoning: a.reasoning,
        };
        let models: Vec<ModelUsage> = a
            .models
            .iter()
            .map(|m| ModelUsage {
                model: safe_text(&m.model, 160),
                ..m.clone()
            })
            .collect();
        let mut daily_365 = vec![0u64; crate::analytics::MAX_HISTORY_DAYS];
        let off = daily_365.len().saturating_sub(self.daily_burn_7d.len());
        for (dst, src) in daily_365[off..].iter_mut().zip(&self.daily_burn_7d) {
            *dst = *src;
        }
        let earliest_from_7d = self
            .daily_burn_7d
            .iter()
            .enumerate()
            .find(|(_, v)| **v > 0)
            .map(|(i, _)| {
                let days_ago = self.daily_burn_7d.len().saturating_sub(1 + i) as i64;
                self.observed_at_ms
                    .saturating_sub(days_ago.saturating_mul(crate::analytics::DAY))
            })
            .or(self.last_activity_at_ms);
        // Populate each timeframe summary strictly from timeframe-accurate Crew fields:
        // `five_hour_analysis` belongs solely to the 5h Metrics fields (never fabricated onto 1h,
        // 24h, or 7d), and >7d horizons (`d30`, `d90`, `y1`) remain zeroed/unreported with
        // `from_crew = true` + `max_horizon_days = 7` unless local >7d rollups are merged in `apply()`.
        let h1 = crate::analytics::WindowSummary {
            tokens: self.tokens_1h,
            previous_tokens: Some(self.tokens_prev_1h),
            ..Default::default()
        };
        let h24 = crate::analytics::WindowSummary {
            tokens: self.tokens_24h,
            previous_tokens: Some(self.tokens_prev_24h),
            ..Default::default()
        };
        let d7 = crate::analytics::WindowSummary {
            tokens: self.tokens_7d,
            previous_tokens: None,
            estimated_api_usd: self.est_api_value_7d_usd,
            ..Default::default()
        };
        Metrics {
            observed_at: self.observed_at_ms,
            from_crew: true,
            max_horizon_days: 7,
            earliest_activity: earliest_from_7d,
            tokens_1m: self.tokens_1m,
            previous_1m: self.tokens_prev_1m,
            tokens_1h: self.tokens_1h,
            previous_1h: self.tokens_prev_1h,
            tokens_5h: self.tokens_5h,
            previous_5h: self.tokens_prev_5h,
            tokens_24h: self.tokens_24h,
            previous_24h: self.tokens_prev_24h,
            tokens_7d: self.tokens_7d,
            composition_5h: comp,
            velocity: self.burn_velocity_tokens_per_min,
            tokens_per_second: self.burn_tokens_per_sec,
            minute_burn: self.minute_burn_1h.clone(),
            daily_burn: self.daily_burn_7d.clone(),
            daily_burn_365d: daily_365,
            estimated_api_5h: a.estimated_api_usd,
            estimated_api_7d: self.est_api_value_7d_usd,
            cache_savings_5h: a.cache_savings_usd,
            turns_5h: a.turns,
            sessions_5h: a.sessions,
            last_activity: self.last_activity_at_ms,
            top_models: models,
            windows: crate::analytics::TimeframeMetrics {
                h1,
                h24,
                d7,
                d30: crate::analytics::WindowSummary::default(),
                d90: crate::analytics::WindowSummary::default(),
                y1: crate::analytics::WindowSummary::default(),
            },
            ..Default::default()
        }
    }
}

pub(super) fn read(
    c: &Connection,
    now: i64,
    cache: &mut BTreeMap<String, Observation>,
) -> Result<()> {
    if !table(c, "account_telemetry_cache") {
        return Ok(());
    }
    let mut stmt = c.prepare("SELECT substr(profile_id,1,65),substr(harness_type,1,32),schema_version,observed_at_ms,substr(body,1,65537) FROM account_telemetry_cache LIMIT 201")?;
    let mut batch = BTreeMap::new();
    let mut bytes = 0usize;
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, u32>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, String>(4)?,
        ))
    })? {
        let (id, harness, version, at, body) = row?;
        bytes = bytes.saturating_add(body.len());
        ensure!(
            version == 1 && body.len() <= 65_536 && bytes <= 2 * 1024 * 1024 && batch.len() < 200,
            "Invalid telemetry cache envelope"
        );
        let observation: Observation = serde_json::from_str(&body)?;
        observation.validate(&id, &harness, at, now)?;
        ensure!(
            batch
                .insert(format!("{harness}:{id}"), observation)
                .is_none(),
            "Duplicate telemetry identity"
        );
    }
    // A malformed or partially readable batch never replaces the last complete observations.
    for (key, row) in batch {
        if cache
            .get(&key)
            .is_none_or(|previous| row.observed_at_ms >= previous.observed_at_ms)
        {
            cache.insert(key, row);
        }
    }
    Ok(())
}

pub(super) fn apply(result: &mut Snapshot, cache: &mut BTreeMap<String, Observation>) {
    cache.retain(|key, _| result.accounts.iter().any(|a| &a.key == key));
    for account in &mut result.accounts {
        let Some(observation) = cache.get(&account.key) else {
            continue;
        };
        let local_prev = account.metrics.clone();
        let mut merged = observation.metrics();
        let local_has_usage = local_prev.tokens_1m > 0
            || local_prev.tokens_1h > 0
            || local_prev.tokens_24h > 0
            || local_prev.tokens_7d > 0
            || local_prev.windows.y1.tokens > 0
            || local_prev.daily_burn_365d.iter().any(|&v| v > 0);
        let crew_is_zero = merged.tokens_1m == 0
            && merged.tokens_1h == 0
            && merged.tokens_24h == 0
            && merged.tokens_7d == 0;
        let local_newer_activity = match (local_prev.last_activity, merged.last_activity) {
            (Some(local_at), Some(crew_at)) => local_at > crew_at,
            (Some(_), None) => true,
            _ => false,
        };
        let local_tracks_more_recent = local_prev.tokens_1m > merged.tokens_1m
            || local_prev.tokens_1h > merged.tokens_1h
            || local_prev.tokens_24h > merged.tokens_24h;
        let keep_local_metrics =
            local_has_usage && (crew_is_zero || local_newer_activity || local_tracks_more_recent);
        if keep_local_metrics {
            account.metrics = local_prev;
            account.coverage = "Local logs · fresher than Crew collector".into();
        } else {
            // Preserve local transcript scanner's high-res buckets & >7d historical rollups when available.
            if local_prev.hourly_burn_24h.iter().any(|&v| v > 0) {
                merged.hourly_burn_24h = local_prev.hourly_burn_24h;
            }
            if local_prev.burn_15s_1h.iter().any(|&v| v > 0) {
                merged.burn_15s_1h = local_prev.burn_15s_1h;
            }
            if local_prev.minute_burn_24h.iter().any(|&v| v > 0) {
                merged.minute_burn_24h = local_prev.minute_burn_24h;
            }
            if local_prev.burn_15m_7d.iter().any(|&v| v > 0) {
                merged.burn_15m_7d = local_prev.burn_15m_7d;
            }
            if local_prev.burn_1h_30d.iter().any(|&v| v > 0) {
                merged.burn_1h_30d = local_prev.burn_1h_30d;
            }
            if local_prev.burn_6h_90d.iter().any(|&v| v > 0) {
                merged.burn_6h_90d = local_prev.burn_6h_90d;
            }
            if let Some(le) = local_prev.earliest_activity {
                merged.earliest_activity =
                    Some(merged.earliest_activity.map_or(le, |ce| ce.min(le)));
            }
            if local_prev.daily_burn_365d.len() == crate::analytics::MAX_HISTORY_DAYS {
                let older_end = crate::analytics::MAX_HISTORY_DAYS - 7;
                if local_prev.daily_burn_365d[..older_end]
                    .iter()
                    .any(|&v| v > 0)
                {
                    merged.daily_burn_365d[..older_end]
                        .copy_from_slice(&local_prev.daily_burn_365d[..older_end]);
                    merged.max_horizon_days = crate::analytics::MAX_HISTORY_DAYS as u16;
                    merged.windows.d30 = local_prev.windows.d30;
                    merged.windows.d90 = local_prev.windows.d90;
                    merged.windows.y1 = local_prev.windows.y1;
                }
            }
            if let Some(la) = local_prev.last_activity {
                merged.last_activity = Some(merged.last_activity.map_or(la, |ca| ca.max(la)));
            }
            account.metrics = merged;
            if account.root.is_dir() {
                account.coverage = format!(
                    "Crew telemetry · {}",
                    match observation.data_source.as_str() {
                        "provider_rate_limits" => "provider quota and local history",
                        "local_session_logs" => "local session history",
                        _ => "Crew ledger",
                    }
                );
            }
        }
        // Never let empty Crew `auth_required` telemetry clobber Trogdor's missing-directory
        // diagnostic when an inactive profile folder does not exist on disk, and never clobber
        // fresher direct/local quota observations or wipe `local_budget` windows with older Crew rows.
        let missing_dir_without_vendor =
            !account.root.is_dir() && observation.vendor_limits.is_empty();
        let existing_non_local_observed = account
            .limits
            .iter()
            .filter(|l| !l.local_budget)
            .map(|l| l.observed_at)
            .max();
        let incoming_observed = observation.quota_observed_at_ms.unwrap_or(0);
        let fresher_existing_quota = match existing_non_local_observed {
            Some(existing_ts) => {
                observation.quota_observed_at_ms.is_none()
                    || observation.vendor_limits.is_empty()
                    || incoming_observed < existing_ts
                    || (incoming_observed == existing_ts
                        && crate::quota::is_trogdor_source(&account.vendor_source))
            }
            None => {
                crate::quota::is_trogdor_source(&account.vendor_source)
                    && account.quota_checked_at > 0
                    && incoming_observed < account.quota_checked_at
            }
        };
        if !missing_dir_without_vendor && !fresher_existing_quota {
            let local_budgets: Vec<Limit> = account
                .limits
                .iter()
                .filter(|l| l.local_budget)
                .cloned()
                .collect();
            if observation.plan_type.is_some() || account.plan_type.is_none() {
                account.plan_type = observation.plan_type.as_ref().map(|s| safe_text(s, 100));
            }
            account.quota_status = observation.quota_status.clone();
            account.quota_summary = observation
                .vendor_unit_summary
                .as_ref()
                .map(|s| safe_text(s, 512));
            account.vendor_source = "Crew live collector".into();
            let unconfirmed =
                observation.quota_status != "fresh" || observation.quota_observed_at_ms.is_none();
            let mut limits: Vec<Limit> = observation
                .vendor_limits
                .iter()
                .map(|w| Limit {
                    label: safe_text(&format!("{} · {}", w.group, w.window_label), 160),
                    used_pct: w.used_pct,
                    reset_at: w.reset_at_ms.and_then(crate::quota::valid_timestamp_ms),
                    observed_at: incoming_observed,
                    local_budget: false,
                    unconfirmed,
                })
                .collect();
            limits.extend(local_budgets);
            account.limits = limits;
        }
    }
    for provider in &mut result.providers {
        let accounts: Vec<_> = result
            .accounts
            .iter()
            .filter(|a| a.harness == provider.harness)
            .collect();
        let published = accounts.iter().filter(|a| a.metrics.from_crew).count();
        if published == accounts.len() && published > 0 {
            let crew_combined = Metrics::combine(accounts.iter().map(|a| &a.metrics));
            let provider_local_has_usage = provider.metrics.tokens_1m > 0
                || provider.metrics.tokens_1h > 0
                || provider.metrics.tokens_24h > 0
                || provider.metrics.tokens_7d > 0;
            let crew_combined_zero = crew_combined.tokens_1m == 0
                && crew_combined.tokens_1h == 0
                && crew_combined.tokens_24h == 0
                && crew_combined.tokens_7d == 0;
            let provider_local_fresher =
                match (provider.metrics.last_activity, crew_combined.last_activity) {
                    (Some(local_at), Some(crew_at)) => local_at > crew_at,
                    (Some(_), None) => true,
                    _ => false,
                };
            if provider_local_has_usage && (crew_combined_zero || provider_local_fresher) {
                provider.coverage = "Local logs · fresher than Crew collector".into();
            } else {
                provider.metrics = crew_combined;
                provider.unassigned_tokens_24h = 0;
                provider.coverage = "Crew collector · all registered accounts".into();
            }
        } else if published > 0 {
            provider.coverage = format!(
                "Local logs · Crew feed covers {published}/{} accounts; totals use logs only",
                accounts.len()
            );
        }
    }
    result.metrics = Metrics::combine(result.providers.iter().map(|p| &p.metrics));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const NOW: i64 = 1_800_000_000_000;

    fn observation(id: &str) -> serde_json::Value {
        json!({"harness":"codex", "profileId":id, "dataSource":"local_session_logs",
            "quotaStatus":"fresh", "quotaObservedAtMs":NOW - 90_000,
            "planType":"pro", "vendorUnitSummary":"Provider subscription windows",
            "vendorLimits":[{"group":"Codex", "windowLabel":"5 hours", "usedPct":25.0, "resetAtMs":NOW + 3_600_000},
                {"group":"Codex", "windowLabel":"Weekly", "usedPct":65.0, "resetAtMs":NOW + 86_400_000}],
            "tokens1m":10, "tokensPrev1m":5, "tokens1h":30, "tokensPrev1h":20,
            "tokens5h":100, "tokensPrev5h":50, "tokens24h":200, "tokensPrev24h":300,
            "tokens7d":700, "dailyBurn7d":[100,100,100,100,100,100,100], "minuteBurn1h":vec![1;60],
            "fiveHourAnalysis":{"input":40,"output":20,"cacheRead":30,"cacheWrite":10,"reasoning":5,
                "turns":2,"sessions":1,"estimatedApiUsd":0.4,"cacheSavingsUsd":0.2,
                "models":[{"model":"test-model","tokens":100,"turns":2}]},
            "burnTokensPerSec":1.0, "burnVelocityTokensPerMin":10.0, "estApiValue7dUsd":2.0,
            "lastActivityAtMs":NOW - 1_000, "observedAtMs":NOW})
    }
    fn database() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE account_telemetry_cache(profile_id TEXT, harness_type TEXT, schema_version INTEGER, observed_at_ms INTEGER, body TEXT)").unwrap();
        db
    }
    fn put(db: &Connection, id: &str, body: serde_json::Value) {
        db.execute(
            "INSERT INTO account_telemetry_cache VALUES (?1,'codex',1,?2,?3)",
            rusqlite::params![id, body["observedAtMs"].as_i64().unwrap(), body.to_string()],
        )
        .unwrap();
    }
    fn snapshot() -> Snapshot {
        Snapshot {
            observed_at: NOW,
            accounts: ["alpha", "beta"]
                .into_iter()
                .map(|id| Account {
                    key: format!("codex:{id}"),
                    id: id.into(),
                    harness: "codex".into(),
                    ..Default::default()
                })
                .collect(),
            providers: vec![ProviderUsage {
                harness: "codex".into(),
                accounts: 2,
                metrics: Metrics {
                    tokens_24h: 999,
                    ..Default::default()
                },
                ..Default::default()
            }],
            ..Default::default()
        }
    }
    #[test]
    fn exported_reset_milliseconds_keep_valid_dates_and_drop_placeholders_without_losing_quota() {
        for (at, expected) in [
            (0, None),
            (1, None),
            (i64::MAX, None),
            (NOW + 60_000, Some(NOW + 60_000)),
        ] {
            let db = database();
            let mut body = observation("alpha");
            body["vendorLimits"][0]["resetAtMs"] = json!(at);
            put(&db, "alpha", body);
            let mut cache = BTreeMap::new();
            read(&db, NOW, &mut cache).unwrap();
            let mut result = snapshot();
            apply(&mut result, &mut cache);
            let limit = &result.accounts[0].limits[0];
            assert_eq!(limit.reset_at, expected);
            assert_eq!(limit.used_pct, 25.);
            assert_eq!(limit.observed_at, NOW - 90_000);
        }
    }

    #[test]
    fn same_account_metrics_and_original_quota_timestamp_without_double_counting() {
        let db = database();
        for id in ["alpha", "beta"] {
            put(&db, id, observation(id));
        }
        let mut cache = BTreeMap::new();
        read(&db, NOW, &mut cache).unwrap();
        let mut result = snapshot();
        apply(&mut result, &mut cache);
        assert_eq!(result.accounts[0].metrics.tokens_24h, 200);
        assert_eq!(result.accounts[0].metrics.composition_5h.total(), 100);
        assert_eq!(result.accounts[0].limits.len(), 2);
        assert_eq!(result.accounts[0].limits[0].observed_at, NOW - 90_000);
        assert!(result.accounts[0].limits[0].fresh(NOW));
        assert_eq!(result.providers[0].metrics.tokens_24h, 400);
        assert_eq!(result.metrics.tokens_24h, 400); // not 999+400
        assert_eq!(result.metrics.top_models[0].tokens, 200);
        assert_eq!(result.metrics.minute_burn, vec![2; 60]);
        assert_eq!(result.metrics.estimated_api_7d, 4.);
        apply(&mut result, &mut cache);
        assert!(!result.accounts[0].limits[0].fresh(NOW + 180_000));
        assert!(!result.metrics.fresh(NOW + 180_000));
        assert_eq!(result.metrics.observed_at, NOW);
    }
    #[test]
    fn partial_feed_does_not_replace_provider_totals_with_partial_account_sum() {
        let db = database();
        put(&db, "alpha", observation("alpha"));
        let mut cache = BTreeMap::new();
        read(&db, NOW, &mut cache).unwrap();
        let mut result = snapshot();
        apply(&mut result, &mut cache);
        assert_eq!(result.accounts[0].metrics.tokens_24h, 200);
        assert_eq!(result.providers[0].metrics.tokens_24h, 999);
        assert!(result.providers[0].coverage.contains("1/2"));
    }
    #[test]
    fn malformed_batch_is_atomic_and_stale_status_cannot_freshen_quota() {
        let db = database();
        put(&db, "alpha", observation("alpha"));
        let mut cache = BTreeMap::new();
        read(&db, NOW, &mut cache).unwrap();
        let mut bad = observation("beta");
        bad["vendorLimits"][0]["usedPct"] = json!(101.);
        put(&db, "beta", bad);
        assert!(read(&db, NOW, &mut cache).is_err());
        assert_eq!(cache.len(), 1);
        let mut row = cache["codex:alpha"].clone();
        row.quota_status = "stale".into();
        row.quota_observed_at_ms = Some(NOW);
        cache.insert("codex:alpha".into(), row);
        let mut result = snapshot();
        apply(&mut result, &mut cache);
        assert!(!result.accounts[0].limits[0].fresh(NOW));
    }
    #[test]
    fn hostile_envelopes_and_out_of_order_updates_cannot_replace_observations() {
        let db = database();
        put(&db, "alpha", observation("alpha"));
        let mut cache = BTreeMap::new();
        read(&db, NOW, &mut cache).unwrap();
        let mut older = observation("alpha");
        older["observedAtMs"] = json!(NOW - 1);
        older["lastActivityAtMs"] = json!(NOW - 1000);
        older["tokens24h"] = json!(9999);
        let old_db = database();
        put(&old_db, "alpha", older);
        read(&old_db, NOW, &mut cache).unwrap();
        assert_eq!(cache["codex:alpha"].tokens_24h, 200);
        for (field, value) in [
            ("profileId", json!("different")),
            ("quotaStatus", json!("unknown")),
            ("observedAtMs", json!(NOW + 10_000)),
            ("quotaObservedAtMs", json!(NOW + 1)),
            ("minuteBurn1h", json!([1, 2])),
            ("planType", json!("x".repeat(65_537))),
        ] {
            let db = database();
            let mut hostile = observation("alpha");
            hostile[field] = value;
            put(&db, "alpha", hostile);
            assert!(read(&db, NOW, &mut cache).is_err(), "{field}");
            assert_eq!(cache["codex:alpha"].tokens_24h, 200);
        }
        put(&db, "alpha", observation("alpha"));
        assert!(read(&db, NOW, &mut cache).is_err());
    }

    #[test]
    fn stale_or_zero_crew_telemetry_never_overwrites_fresher_local_usage() {
        let db = database();
        // Zeroed Crew collector row (e.g., Codex/Grok collector reporting 0 while local logs are active).
        let mut zero_obs = observation("alpha");
        zero_obs["tokens1m"] = json!(0);
        zero_obs["tokensPrev1m"] = json!(0);
        zero_obs["tokens1h"] = json!(0);
        zero_obs["tokensPrev1h"] = json!(0);
        zero_obs["tokens5h"] = json!(0);
        zero_obs["tokensPrev5h"] = json!(0);
        zero_obs["tokens24h"] = json!(0);
        zero_obs["tokensPrev24h"] = json!(0);
        zero_obs["tokens7d"] = json!(0);
        zero_obs["dailyBurn7d"] = json!([0, 0, 0, 0, 0, 0, 0]);
        zero_obs["minuteBurn1h"] = json!(vec![0; 60]);
        zero_obs["burnTokensPerSec"] = json!(0.0);
        zero_obs["burnVelocityTokensPerMin"] = json!(0.0);
        zero_obs["lastActivityAtMs"] = json!(null);
        put(&db, "alpha", zero_obs);

        // Lagging Crew collector row (last activity 3m ago, 1m=0, 1h=50 while local logs show 1m=620, 1h=4300).
        let mut stale_obs = observation("beta");
        stale_obs["tokens1m"] = json!(0);
        stale_obs["tokens1h"] = json!(50);
        stale_obs["tokens24h"] = json!(200);
        stale_obs["lastActivityAtMs"] = json!(NOW - 180_000);
        put(&db, "beta", stale_obs);

        let mut cache = BTreeMap::new();
        read(&db, NOW, &mut cache).unwrap();

        let mut result = snapshot();
        result.accounts[0].metrics = Metrics {
            observed_at: NOW,
            tokens_1m: 120,
            tokens_1h: 2_400,
            tokens_24h: 24_000,
            tokens_7d: 69_000,
            last_activity: Some(NOW - 5_000),
            ..Default::default()
        };
        result.accounts[1].metrics = Metrics {
            observed_at: NOW,
            tokens_1m: 620,
            tokens_1h: 4_300,
            tokens_24h: 66_000,
            tokens_7d: 150_000,
            last_activity: Some(NOW - 2_000),
            ..Default::default()
        };
        result.providers[0].metrics = Metrics::combine(result.accounts.iter().map(|a| &a.metrics));
        result.metrics = result.providers[0].metrics.clone();

        apply(&mut result, &mut cache);

        // Fresher local usage MUST survive for both accounts, the provider, and overall totals.
        assert_eq!(result.accounts[0].metrics.tokens_1m, 120);
        assert_eq!(result.accounts[0].metrics.tokens_24h, 24_000);
        assert!(!result.accounts[0].metrics.from_crew);
        assert_eq!(result.accounts[1].metrics.tokens_1m, 620);
        assert_eq!(result.accounts[1].metrics.tokens_1h, 4_300);
        assert!(!result.accounts[1].metrics.from_crew);
        assert_eq!(result.providers[0].metrics.tokens_1m, 740);
        assert_eq!(result.providers[0].metrics.tokens_1h, 6_700);
        assert_eq!(result.metrics.tokens_1m, 740);
        assert_eq!(result.metrics.tokens_24h, 90_000);
        // Crew quota limits still attach cleanly even when local usage metrics win.
        assert_eq!(result.accounts[0].limits.len(), 2);
        assert_eq!(result.accounts[1].limits.len(), 2);
    }

    #[test]
    fn validate_rejects_fresh_quota_without_timestamp_or_vendor_limits() {
        let mut cache = BTreeMap::new();

        let mut missing_ts = observation("alpha");
        missing_ts["quotaStatus"] = json!("fresh");
        missing_ts["quotaObservedAtMs"] = json!(null);
        let db1 = database();
        put(&db1, "alpha", missing_ts);
        assert!(
            read(&db1, NOW, &mut cache).is_err(),
            "quotaStatus=fresh without quotaObservedAtMs must be rejected"
        );

        let mut empty_limits = observation("alpha");
        empty_limits["quotaStatus"] = json!("fresh");
        empty_limits["vendorLimits"] = json!([]);
        let db2 = database();
        put(&db2, "alpha", empty_limits);
        assert!(
            read(&db2, NOW, &mut cache).is_err(),
            "quotaStatus=fresh with empty vendorLimits must be rejected"
        );
    }

    #[test]
    fn apply_is_monotonic_against_fresher_limits_and_preserves_local_budget_windows() {
        let db = database();
        put(&db, "alpha", observation("alpha")); // quotaObservedAtMs = NOW - 90_000
        put(&db, "beta", observation("beta")); // quotaObservedAtMs = NOW - 90_000
        let mut cache = BTreeMap::new();
        read(&db, NOW, &mut cache).unwrap();

        let mut result = snapshot();
        // `alpha` already has a FRESHER non-local limit (NOW - 5_000) + a `local_budget` window.
        result.accounts[0].vendor_source = "Account-owned session log".into();
        result.accounts[0].quota_status = "fresh".into();
        result.accounts[0].plan_type = Some("team".into());
        result.accounts[0].limits = vec![
            Limit {
                label: "Codex · 5h log".into(),
                used_pct: 12.0,
                reset_at: Some(NOW + 3_600_000),
                observed_at: NOW - 5_000,
                local_budget: false,
                unconfirmed: false,
            },
            Limit {
                label: "Rolling 24h local budget".into(),
                used_pct: 40.0,
                reset_at: None,
                observed_at: NOW - 1_000,
                local_budget: true,
                unconfirmed: false,
            },
        ];

        // `beta` has an OLDER non-local limit (NOW - 300_000) + a `local_budget` window.
        result.accounts[1].vendor_source = "Account-owned session log".into();
        result.accounts[1].limits = vec![
            Limit {
                label: "Codex · old log".into(),
                used_pct: 90.0,
                reset_at: Some(NOW + 3_600_000),
                observed_at: NOW - 300_000,
                local_budget: false,
                unconfirmed: false,
            },
            Limit {
                label: "Rolling 24h local budget".into(),
                used_pct: 55.0,
                reset_at: None,
                observed_at: NOW - 1_000,
                local_budget: true,
                unconfirmed: false,
            },
        ];

        apply(&mut result, &mut cache);

        // `alpha`: older Crew observation (NOW - 90_000) MUST NOT clobber fresher limit (NOW - 5_000)!
        assert_eq!(
            result.accounts[0].vendor_source,
            "Account-owned session log"
        );
        assert_eq!(result.accounts[0].plan_type.as_deref(), Some("team"));
        assert_eq!(result.accounts[0].limits.len(), 2);
        assert_eq!(result.accounts[0].limits[0].used_pct, 12.0);
        assert_eq!(result.accounts[0].limits[0].observed_at, NOW - 5_000);
        assert!(result.accounts[0].limits[1].local_budget);
        assert_eq!(result.accounts[0].limits[1].used_pct, 40.0);

        // `beta`: newer Crew observation (NOW - 90_000 > NOW - 300_000) updates vendor limits
        // while preserving the `local_budget` window!
        assert_eq!(result.accounts[1].vendor_source, "Crew live collector");
        assert_eq!(result.accounts[1].limits.len(), 3);
        assert_eq!(result.accounts[1].limits[0].used_pct, 25.0);
        assert_eq!(result.accounts[1].limits[0].observed_at, NOW - 90_000);
        assert!(!result.accounts[1].limits[0].unconfirmed);
        assert!(result.accounts[1].limits[2].local_budget);
        assert_eq!(result.accounts[1].limits[2].used_pct, 55.0);

        // Direct in-memory defensive guard: if an Observation with `quota_observed_at_ms = None`
        // reaches `apply()`, any emitted limit MUST be marked `unconfirmed = true`.
        let mut unconf = cache["codex:beta"].clone();
        unconf.quota_observed_at_ms = None;
        cache.insert("codex:beta".into(), unconf);
        let mut blank = snapshot();
        let tmp = tempfile::tempdir().unwrap();
        blank.accounts[1].root = tmp.path().to_path_buf();
        apply(&mut blank, &mut cache);
        assert!(blank.accounts[1].limits.iter().all(|l| l.unconfirmed));
    }

    #[test]
    fn observation_metrics_do_not_fabricate_non_5h_breakdowns_or_clone_7d_into_longer_horizons() {
        let obs: Observation = serde_json::from_value(observation("alpha")).unwrap();
        let m = obs.metrics();

        assert!(m.from_crew);
        assert_eq!(m.max_horizon_days, 7);
        assert_eq!(m.effective_horizon_days(), 7);

        // 5-hour fields remain populated on explicit `*_5h` Metrics slots.
        assert_eq!(m.tokens_5h, 100);
        assert_eq!(m.composition_5h.total(), 100);
        assert_eq!(m.estimated_api_5h, 0.4);
        assert_eq!(m.cache_savings_5h, 0.2);
        assert_eq!(m.turns_5h, 2);
        assert_eq!(m.sessions_5h, 1);
        assert_eq!(m.top_models.len(), 1);

        // 1h and 24h windows carry ONLY timeframe-accurate tokens/previous_tokens — zero fabricated 5h USD/composition/turns/models.
        assert_eq!(m.windows.h1.tokens, 30);
        assert_eq!(m.windows.h1.previous_tokens, Some(20));
        assert_eq!(m.windows.h1.estimated_api_usd, 0.0);
        assert_eq!(m.windows.h1.cache_savings_usd, 0.0);
        assert_eq!(m.windows.h1.composition.total(), 0);
        assert_eq!(m.windows.h1.turns, 0);
        assert_eq!(m.windows.h1.sessions, 0);
        assert!(m.windows.h1.top_models.is_empty());

        assert_eq!(m.windows.h24.tokens, 200);
        assert_eq!(m.windows.h24.previous_tokens, Some(300));
        assert_eq!(m.windows.h24.estimated_api_usd, 0.0);
        assert_eq!(m.windows.h24.cache_savings_usd, 0.0);
        assert_eq!(m.windows.h24.composition.total(), 0);
        assert_eq!(m.windows.h24.turns, 0);
        assert_eq!(m.windows.h24.sessions, 0);
        assert!(m.windows.h24.top_models.is_empty());

        // 7d window carries ONLY 7d tokens and 7d USD — zero fabricated 5h composition/cache_savings/turns/models.
        assert_eq!(m.windows.d7.tokens, 700);
        assert_eq!(m.windows.d7.previous_tokens, None);
        assert_eq!(m.windows.d7.estimated_api_usd, 2.0);
        assert_eq!(m.windows.d7.cache_savings_usd, 0.0);
        assert_eq!(m.windows.d7.composition.total(), 0);
        assert_eq!(m.windows.d7.turns, 0);
        assert_eq!(m.windows.d7.sessions, 0);
        assert!(m.windows.d7.top_models.is_empty());

        // Unsupported >7d horizons (`d30`, `d90`, `y1`) stay zeroed/unreported instead of cloning `d7`.
        for w in [&m.windows.d30, &m.windows.d90, &m.windows.y1] {
            assert_eq!(w.tokens, 0);
            assert_eq!(w.previous_tokens, None);
            assert_eq!(w.estimated_api_usd, 0.0);
            assert_eq!(w.cache_savings_usd, 0.0);
            assert_eq!(w.composition.total(), 0);
            assert_eq!(w.turns, 0);
            assert_eq!(w.sessions, 0);
            assert!(w.top_models.is_empty());
        }
    }
}
