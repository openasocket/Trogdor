//! Shared, deterministic telemetry projections consumed by Usage, macOS AppKit status panel,
//! and cross-platform Iced status window. Zero UI-side math duplication.
use crate::{appearance, monitoring};
use std::collections::BTreeMap;
use trogdor::{
    analytics::{Metrics, Timeframe, finite_non_neg},
    crew,
    valuation::{ModelPricing, classify_model},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) enum BurnFreshness {
    Live,
    Mixed,
    Stale,
    Unobserved,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) enum BurnAttributionMode {
    LivePace,
    Window24h,
    Idle,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(crate) struct ProviderShare {
    pub provider: String,
    pub label: String,
    pub value: f64,
    pub share: f64,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(crate) struct AccountBurnRow {
    pub key: Option<String>,
    pub provider: String,
    pub label: String,
    pub value: f64,
    pub bar_ratio: f64,
    pub share: f64,
    pub live: bool,
    pub rate_label: String,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(crate) struct BurnBreakdown {
    pub freshness: BurnFreshness,
    pub mode: BurnAttributionMode,
    pub total_live_velocity: f64,
    pub total_24h_tokens: u64,
    pub active_burning: usize,
    pub total_accounts: usize,
    pub headline: String,
    pub status_pill: String,
    pub provider_heading: String,
    pub account_heading: String,
    pub providers: Vec<ProviderShare>,
    pub accounts: Vec<AccountBurnRow>,
    pub hidden_accounts: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct SortInput {
    pub key: String,
    pub provider: String,
    pub name: String,
    pub is_cloud: bool,
    pub active: bool,
    pub active_sessions: usize,
    pub fresh: bool,
    pub live_velocity: f64,
    pub tokens_24h: u64,
    pub last_activity: Option<i64>,
}

/// Strict total order (INV-SORT-05): actively burning accounts first (highest live velocity),
/// then active/session accounts, then 24h volume, then recency, with deterministic key tie-break.
pub(crate) fn compare_accounts(a: &SortInput, b: &SortInput) -> std::cmp::Ordering {
    let a_burn = if a.fresh {
        finite_non_neg(a.live_velocity)
    } else {
        0.0
    };
    let b_burn = if b.fresh {
        finite_non_neg(b.live_velocity)
    } else {
        0.0
    };
    let a_burning = a_burn > 0.0;
    let b_burning = b_burn > 0.0;

    b_burning
        .cmp(&a_burning)
        .then_with(|| b_burn.total_cmp(&a_burn))
        .then_with(|| b.active.cmp(&a.active))
        .then_with(|| b.active_sessions.cmp(&a.active_sessions))
        .then_with(|| b.tokens_24h.cmp(&a.tokens_24h))
        .then_with(|| b.last_activity.cmp(&a.last_activity))
        .then_with(|| a.is_cloud.cmp(&b.is_cloud))
        .then_with(|| a.provider.cmp(&b.provider))
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        .then_with(|| a.key.cmp(&b.key))
}

#[derive(Clone, Debug)]
pub(crate) struct AccountBurnInput {
    pub key: String,
    pub provider: String,
    pub label: String,
    pub fresh: bool,
    pub velocity: f64,
    pub tokens_24h: u64,
}

const MAX_PROVIDER_SLICES: usize = 5;
const MAX_ACCOUNT_BARS: usize = 5;

/// Overflow-safe addition for non-negative finite rates and dollar estimates (never produces +Inf/NaN).
fn safe_add(a: f64, b: f64) -> f64 {
    let a = finite_non_neg(a);
    let b = finite_non_neg(b);
    let sum = a + b;
    if sum.is_finite() { sum } else { f64::MAX }
}

/// Overflow-safe ratio in [0.0, 1.0]; returns 0.0 for NaN/Inf/non-positive denominators.
fn safe_ratio(num: f64, den: f64) -> f64 {
    let num = finite_non_neg(num);
    let den = finite_non_neg(den);
    if den <= 0.0 {
        return 0.0;
    }
    let r = num / den;
    if r.is_finite() {
        r.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Normalize non-negative finite values into shares summing to <= 1.0 without overflowing on f64::MAX.
fn normalized_shares(values: &[f64]) -> Vec<f64> {
    let max_v = values
        .iter()
        .map(|&v| finite_non_neg(v))
        .fold(0.0_f64, f64::max);
    if max_v <= 0.0 {
        return vec![0.0; values.len()];
    }
    let scaled: Vec<f64> = values
        .iter()
        .map(|&v| safe_ratio(finite_non_neg(v), max_v))
        .collect();
    let scaled_sum: f64 = scaled.iter().copied().sum();
    if !scaled_sum.is_finite() || scaled_sum <= 0.0 {
        return vec![0.0; values.len()];
    }
    scaled
        .into_iter()
        .map(|s| safe_ratio(s, scaled_sum))
        .collect()
}

/// Canonical aggregate burn breakdown (INV-BURN-01..03).
/// Only token-based accounts/providers enter token burn; OpenRouter USD is never mixed in.
pub(crate) fn burn_breakdown(
    accounts: &[AccountBurnInput],
    usage_snapshot: Option<&crew::Snapshot>,
    total_accounts: usize,
    now: i64,
) -> BurnBreakdown {
    let any_observed = accounts
        .iter()
        .any(|a| a.tokens_24h > 0 || finite_non_neg(a.velocity) > 0.0)
        || usage_snapshot.is_some_and(|s| s.observed_at > 0);
    let fresh_count = accounts.iter().filter(|a| a.fresh).count();
    let stale_count = accounts
        .iter()
        .filter(|a| !a.fresh && (a.tokens_24h > 0 || finite_non_neg(a.velocity) > 0.0))
        .count();

    let snap_fresh = usage_snapshot.is_some_and(|s| {
        s.fresh(now) && (s.providers.iter().any(|p| p.metrics.fresh(now)) || s.metrics.fresh(now))
    });
    let freshness = if !any_observed && accounts.is_empty() {
        BurnFreshness::Unobserved
    } else if (fresh_count > 0 || snap_fresh) && stale_count == 0 {
        BurnFreshness::Live
    } else if fresh_count > 0 || snap_fresh {
        BurnFreshness::Mixed
    } else if any_observed {
        BurnFreshness::Stale
    } else {
        BurnFreshness::Unobserved
    };

    // Account-level fresh velocities (sanitized) and 24h totals.
    let mut acct_live_by_provider: BTreeMap<String, f64> = BTreeMap::new();
    let mut acct_24h_by_provider: BTreeMap<String, u64> = BTreeMap::new();
    let mut active_burning = 0usize;
    let mut sum_acct_live = 0.0;
    let mut sum_acct_24h = 0u64;

    for a in accounts {
        let v = if a.fresh {
            finite_non_neg(a.velocity)
        } else {
            0.0
        };
        if v > 0.0 {
            active_burning += 1;
            sum_acct_live = safe_add(sum_acct_live, v);
            let slot = acct_live_by_provider.entry(a.provider.clone()).or_default();
            *slot = safe_add(*slot, v);
        }
        sum_acct_24h = sum_acct_24h.saturating_add(a.tokens_24h);
        let entry = acct_24h_by_provider.entry(a.provider.clone()).or_default();
        *entry = entry.saturating_add(a.tokens_24h);
    }

    // Reconcile against provider snapshot without double-counting unassigned tokens (INV-BURN-02).
    let mut provider_live: BTreeMap<String, f64> = acct_live_by_provider.clone();
    let mut provider_24h: BTreeMap<String, u64> = acct_24h_by_provider.clone();
    let mut unassigned_24h_total = 0u64;
    let mut unassigned_live_total = 0.0;

    if let Some(snap) = usage_snapshot {
        for p in &snap.providers {
            let p_acct_24h = acct_24h_by_provider.get(&p.harness).copied().unwrap_or(0);
            let canonical_24h = p.metrics.tokens_24h.max(p_acct_24h);
            if canonical_24h > 0 {
                provider_24h.insert(p.harness.clone(), canonical_24h);
            }
            let gap_24h = canonical_24h.saturating_sub(p_acct_24h);
            let p_unassigned = p.unassigned_tokens_24h.min(gap_24h);
            unassigned_24h_total = unassigned_24h_total.saturating_add(p_unassigned);

            if snap_fresh && p.metrics.fresh(now) {
                let p_v = finite_non_neg(p.metrics.velocity);
                let p_acct_v = acct_live_by_provider
                    .get(&p.harness)
                    .copied()
                    .unwrap_or(0.0);
                let canonical_v = p_v.max(p_acct_v);
                if canonical_v > 0.0 {
                    provider_live.insert(p.harness.clone(), canonical_v);
                }
                if canonical_v > p_acct_v + 0.5 && p.unassigned_tokens_24h > 0 {
                    unassigned_live_total = safe_add(unassigned_live_total, canonical_v - p_acct_v);
                }
            }
        }
    }

    let total_live_velocity: f64 = provider_live
        .values()
        .copied()
        .fold(0.0_f64, safe_add)
        .max(sum_acct_live);
    let total_24h_tokens: u64 = provider_24h
        .values()
        .copied()
        .fold(0u64, u64::saturating_add)
        .max(sum_acct_24h);

    let mode = if total_live_velocity > 0.0 {
        BurnAttributionMode::LivePace
    } else if total_24h_tokens > 0 {
        BurnAttributionMode::Window24h
    } else {
        BurnAttributionMode::Idle
    };

    // Build bounded provider shares (overflow-proof max-scaled normalization).
    let mut raw_providers: Vec<(String, f64)> = match mode {
        BurnAttributionMode::LivePace => provider_live
            .into_iter()
            .filter(|(_, v)| finite_non_neg(*v) > 0.0)
            .collect(),
        BurnAttributionMode::Window24h => provider_24h
            .into_iter()
            .filter(|(_, v)| *v > 0)
            .map(|(k, v)| (k, v as f64))
            .collect(),
        BurnAttributionMode::Idle => vec![],
    };
    raw_providers.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let mut grouped_providers: Vec<(String, String, f64)> = Vec::new();
    let mut other_sum = 0.0;
    for (i, (provider, value)) in raw_providers.into_iter().enumerate() {
        if i < MAX_PROVIDER_SLICES {
            grouped_providers.push((
                appearance::provider_name(&provider).to_string(),
                provider,
                value,
            ));
        } else {
            other_sum = safe_add(other_sum, value);
        }
    }
    if other_sum > 0.0 {
        grouped_providers.push(("Other".into(), "other".into(), other_sum));
    }
    let p_vals: Vec<f64> = grouped_providers.iter().map(|(_, _, v)| *v).collect();
    let p_shares = normalized_shares(&p_vals);
    let providers: Vec<ProviderShare> = grouped_providers
        .into_iter()
        .zip(p_shares)
        .map(|((label, provider, value), share)| ProviderShare {
            provider,
            label,
            value,
            share,
        })
        .collect();

    // Build bounded horizontal account bars (overflow-proof shares and bar ratios).
    let mut raw_accounts: Vec<(Option<String>, String, String, f64, bool)> = match mode {
        BurnAttributionMode::LivePace => {
            let mut list: Vec<_> = accounts
                .iter()
                .filter_map(|a| {
                    let v = if a.fresh {
                        finite_non_neg(a.velocity)
                    } else {
                        0.0
                    };
                    (v > 0.0).then(|| {
                        (
                            Some(a.key.clone()),
                            a.provider.clone(),
                            a.label.clone(),
                            v,
                            true,
                        )
                    })
                })
                .collect();
            if unassigned_live_total > 0.5 {
                list.push((
                    None,
                    "other".into(),
                    "Unassigned local".into(),
                    unassigned_live_total,
                    true,
                ));
            }
            list
        }
        BurnAttributionMode::Window24h => {
            let mut list: Vec<_> = accounts
                .iter()
                .filter(|a| a.tokens_24h > 0)
                .map(|a| {
                    (
                        Some(a.key.clone()),
                        a.provider.clone(),
                        a.label.clone(),
                        a.tokens_24h as f64,
                        false,
                    )
                })
                .collect();
            if unassigned_24h_total > 0 {
                list.push((
                    None,
                    "other".into(),
                    "Unassigned local".into(),
                    unassigned_24h_total as f64,
                    false,
                ));
            }
            list
        }
        BurnAttributionMode::Idle => vec![],
    };

    raw_accounts.sort_by(|a, b| {
        b.3.total_cmp(&a.3)
            .then_with(|| a.2.to_lowercase().cmp(&b.2.to_lowercase()))
            .then_with(|| a.0.cmp(&b.0))
    });

    let mut grouped_accounts: Vec<(Option<String>, String, String, f64, bool)> = Vec::new();
    let mut hidden_accounts = 0usize;
    let mut other_val = 0.0;
    for (i, item) in raw_accounts.into_iter().enumerate() {
        if i < MAX_ACCOUNT_BARS {
            grouped_accounts.push(item);
        } else {
            hidden_accounts += 1;
            other_val = safe_add(other_val, item.3);
        }
    }
    if hidden_accounts > 0 && other_val > 0.0 {
        grouped_accounts.push((
            None,
            "other".into(),
            format!("+{hidden_accounts} other"),
            other_val,
            mode == BurnAttributionMode::LivePace,
        ));
    }
    let a_vals: Vec<f64> = grouped_accounts.iter().map(|x| x.3).collect();
    let a_shares = normalized_shares(&a_vals);
    let max_val = a_vals.iter().copied().fold(0.0_f64, f64::max);
    let account_rows: Vec<AccountBurnRow> = grouped_accounts
        .into_iter()
        .zip(a_shares)
        .map(|((key, provider, label, value, live), share)| {
            let rate_label = match mode {
                BurnAttributionMode::LivePace => format!("{}/m", monitoring::rate(value)),
                BurnAttributionMode::Window24h => {
                    monitoring::amount(finite_non_neg(value).min(u64::MAX as f64).round() as u64)
                }
                BurnAttributionMode::Idle => "Idle".into(),
            };
            AccountBurnRow {
                key,
                provider,
                label,
                value,
                bar_ratio: safe_ratio(value, max_val),
                share,
                live,
                rate_label,
            }
        })
        .collect();

    let headline = match (mode, freshness) {
        (BurnAttributionMode::LivePace, _) => {
            format!("{} tok/min", monitoring::rate(total_live_velocity))
        }
        (_, BurnFreshness::Stale) => "Stale · refresh needed".into(),
        (BurnAttributionMode::Window24h, _) => {
            format!("0 tok/min · {} / 24h", monitoring::amount(total_24h_tokens))
        }
        (BurnAttributionMode::Idle, _) => "0 tok/min · idle".into(),
    };

    let status_pill = if active_burning > 0 {
        format!(
            "{active_burning} burning · {total_accounts} acct{}",
            if total_accounts == 1 { "" } else { "s" }
        )
    } else if mode == BurnAttributionMode::LivePace {
        format!(
            "Live · {total_accounts} acct{}",
            if total_accounts == 1 { "" } else { "s" }
        )
    } else if freshness == BurnFreshness::Stale {
        "Last known".into()
    } else {
        format!(
            "Idle · {total_accounts} acct{}",
            if total_accounts == 1 { "" } else { "s" }
        )
    };

    let (provider_heading, account_heading) = match mode {
        BurnAttributionMode::LivePace => (
            "BY PROVIDER · LIVE 15M PACE".into(),
            "BY ACCOUNT · LIVE BURN".into(),
        ),
        BurnAttributionMode::Window24h => {
            let suffix = if freshness == BurnFreshness::Stale {
                "LAST KNOWN"
            } else {
                "24H SHARE (IDLE)"
            };
            (
                format!("BY PROVIDER · {suffix}"),
                format!("BY ACCOUNT · {suffix}"),
            )
        }
        BurnAttributionMode::Idle => (
            "BY PROVIDER · NO BURN OBSERVED".into(),
            "BY ACCOUNT · NO BURN OBSERVED".into(),
        ),
    };

    BurnBreakdown {
        freshness,
        mode,
        total_live_velocity,
        total_24h_tokens,
        active_burning,
        total_accounts,
        headline,
        status_pill,
        provider_heading,
        account_heading,
        providers,
        accounts: account_rows,
        hidden_accounts,
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ModelRow {
    pub name: String,
    pub tokens: u64,
    pub turns: u64,
    pub share: f64,
    pub bar_ratio: f64,
    pub pricing: ModelPricing,
    pub slot: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct ModelsValueProjection {
    pub total_5h_tokens: u64,
    pub active_model_count: usize,
    pub models: Vec<ModelRow>,
    pub estimated_api_5h: f64,
    pub estimated_api_7d: f64,
    pub cache_savings_5h: f64,
    pub gross_uncached_5h: f64,
    pub net_share: f64,
    pub savings_share: f64,
    pub cache_hit_pct: Option<f64>,
    pub priced_tokens_7d: u64,
    pub tokens_7d: u64,
    pub pricing_coverage: Option<f64>,
}

const MAX_MODEL_ROWS: usize = 5;

/// Pure projection for the Models & Value view across any selected timeframe.
pub(crate) fn models_value_for_timeframe(m: &Metrics, tf: Timeframe) -> ModelsValueProjection {
    let w = m.window(tf);
    let source_models = if !w.top_models.is_empty() {
        &w.top_models
    } else if tf == Timeframe::Hour1
        && (m.from_crew || m.window(Timeframe::Hours24).top_models.is_empty())
    {
        &m.top_models
    } else {
        &w.top_models
    };
    let mut positive: Vec<&trogdor::analytics::ModelUsage> =
        source_models.iter().filter(|x| x.tokens > 0).collect();
    positive.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.model.cmp(&b.model)));

    let model_sum: u64 = positive
        .iter()
        .map(|x| x.tokens)
        .fold(0u64, u64::saturating_add);
    // Crew telemetry only provides a 5h model breakdown; divide shares by attributed model_sum
    // when Crew's longer-horizon total exceeds model_sum so shares stay truthful (summing to 100%).
    let share_denom = if m.from_crew && model_sum > 0 {
        model_sum
    } else {
        model_sum.max(w.tokens)
    };
    let total_tokens = if m.from_crew && model_sum > 0 && w.tokens > model_sum {
        model_sum
    } else {
        model_sum.max(w.tokens)
    };
    let max_model = positive.first().map_or(0, |x| x.tokens).max(1);

    let mut rows = Vec::new();
    let mut other_tokens = 0u64;
    let mut other_turns = 0u64;
    let mut other_count = 0usize;

    for item in &positive {
        if rows.len() < MAX_MODEL_ROWS {
            let slot = rows.len();
            rows.push(ModelRow {
                name: item.model.clone(),
                tokens: item.tokens,
                turns: item.turns,
                share: if share_denom > 0 {
                    safe_ratio(item.tokens as f64, share_denom as f64)
                } else {
                    0.0
                },
                bar_ratio: safe_ratio(item.tokens as f64, max_model as f64),
                pricing: classify_model(&item.model),
                slot,
            });
        } else {
            other_tokens = other_tokens.saturating_add(item.tokens);
            other_turns = other_turns.saturating_add(item.turns);
            other_count += 1;
        }
    }
    if other_tokens > 0 {
        rows.push(ModelRow {
            name: format!("+{other_count} other models"),
            tokens: other_tokens,
            turns: other_turns,
            share: if share_denom > 0 {
                safe_ratio(other_tokens as f64, share_denom as f64)
            } else {
                0.0
            },
            bar_ratio: safe_ratio(other_tokens as f64, max_model as f64),
            pricing: ModelPricing::Unpriced,
            slot: MAX_MODEL_ROWS,
        });
    }

    let api_window = finite_non_neg(w.estimated_api_usd);
    let api_7d = finite_non_neg(m.estimated_api_7d);
    let saved_window = finite_non_neg(w.cache_savings_usd);
    let gross_window = safe_add(api_window, saved_window);
    let val_shares = normalized_shares(&[api_window, saved_window]);
    let (net_share, savings_share) = (val_shares[0], val_shares[1]);

    let priced_clamped = w.priced_tokens.min(w.tokens);
    let pricing_coverage =
        (!m.from_crew && w.tokens > 0).then(|| safe_ratio(priced_clamped as f64, w.tokens as f64));

    ModelsValueProjection {
        total_5h_tokens: total_tokens,
        active_model_count: positive.len(),
        models: rows,
        estimated_api_5h: api_window,
        estimated_api_7d: api_7d,
        cache_savings_5h: saved_window,
        gross_uncached_5h: gross_window,
        net_share,
        savings_share,
        cache_hit_pct: w.cache_hit().filter(|v| v.is_finite()),
        priced_tokens_7d: priced_clamped,
        tokens_7d: w.tokens,
        pricing_coverage,
    }
}

/// Pure projection for the Models & Value view (INV-VAL-04).
/// Locally sorts positive-token models so unsorted external Crew telemetry renders deterministically.
#[cfg(test)]
pub(crate) fn models_value(m: &Metrics) -> ModelsValueProjection {
    let mut positive: Vec<&trogdor::analytics::ModelUsage> =
        m.top_models.iter().filter(|x| x.tokens > 0).collect();
    positive.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.model.cmp(&b.model)));

    let model_sum: u64 = positive
        .iter()
        .map(|x| x.tokens)
        .fold(0u64, u64::saturating_add);
    let total_5h = model_sum.max(m.tokens_5h);
    let max_model = positive.first().map_or(0, |x| x.tokens).max(1);

    let mut rows = Vec::new();
    let mut other_tokens = 0u64;
    let mut other_turns = 0u64;
    let mut other_count = 0usize;

    for item in &positive {
        if rows.len() < MAX_MODEL_ROWS {
            let slot = rows.len();
            rows.push(ModelRow {
                name: item.model.clone(),
                tokens: item.tokens,
                turns: item.turns,
                share: if total_5h > 0 {
                    safe_ratio(item.tokens as f64, total_5h as f64)
                } else {
                    0.0
                },
                bar_ratio: safe_ratio(item.tokens as f64, max_model as f64),
                pricing: classify_model(&item.model),
                slot,
            });
        } else {
            other_tokens = other_tokens.saturating_add(item.tokens);
            other_turns = other_turns.saturating_add(item.turns);
            other_count += 1;
        }
    }
    if other_tokens > 0 {
        rows.push(ModelRow {
            name: format!("+{other_count} other models"),
            tokens: other_tokens,
            turns: other_turns,
            share: if total_5h > 0 {
                safe_ratio(other_tokens as f64, total_5h as f64)
            } else {
                0.0
            },
            bar_ratio: safe_ratio(other_tokens as f64, max_model as f64),
            pricing: ModelPricing::Unpriced,
            slot: MAX_MODEL_ROWS,
        });
    }

    let api_5h = finite_non_neg(m.estimated_api_5h);
    let api_7d = finite_non_neg(m.estimated_api_7d);
    let saved_5h = finite_non_neg(m.cache_savings_5h);
    let gross_5h = safe_add(api_5h, saved_5h);
    let val_shares = normalized_shares(&[api_5h, saved_5h]);
    let (net_share, savings_share) = (val_shares[0], val_shares[1]);

    let priced_clamped = m.priced_tokens_7d.min(m.tokens_7d);
    let pricing_coverage = (!m.from_crew && m.tokens_7d > 0)
        .then(|| safe_ratio(priced_clamped as f64, m.tokens_7d as f64));

    ModelsValueProjection {
        total_5h_tokens: total_5h,
        active_model_count: positive.len(),
        models: rows,
        estimated_api_5h: api_5h,
        estimated_api_7d: api_7d,
        cache_savings_5h: saved_5h,
        gross_uncached_5h: gross_5h,
        net_share,
        savings_share,
        cache_hit_pct: m.cache_hit().filter(|v| v.is_finite()),
        priced_tokens_7d: priced_clamped,
        tokens_7d: m.tokens_7d,
        pricing_coverage,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trogdor::analytics::ModelUsage;

    #[test]
    fn active_burning_accounts_sort_first_with_nan_safety_and_deterministic_ties() {
        let mut items = [
            SortInput {
                key: "codex:idle".into(),
                provider: "codex".into(),
                name: "Idle".into(),
                is_cloud: false,
                active: false,
                active_sessions: 0,
                fresh: true,
                live_velocity: 0.0,
                tokens_24h: 10_000,
                last_activity: Some(100),
            },
            SortInput {
                key: "claude:nan".into(),
                provider: "claude".into(),
                name: "NaN".into(),
                is_cloud: false,
                active: true,
                active_sessions: 1,
                fresh: true,
                live_velocity: f64::NAN,
                tokens_24h: 500,
                last_activity: Some(200),
            },
            SortInput {
                key: "claude:hot".into(),
                provider: "claude".into(),
                name: "Hot".into(),
                is_cloud: false,
                active: true,
                active_sessions: 1,
                fresh: true,
                live_velocity: 4200.0,
                tokens_24h: 1000,
                last_activity: Some(300),
            },
            SortInput {
                key: "codex:warm".into(),
                provider: "codex".into(),
                name: "Warm".into(),
                is_cloud: false,
                active: false,
                active_sessions: 0,
                fresh: true,
                live_velocity: 900.0,
                tokens_24h: 200,
                last_activity: Some(250),
            },
            SortInput {
                key: "gemini:stale-fast".into(),
                provider: "gemini".into(),
                name: "StaleFast".into(),
                is_cloud: false,
                active: false,
                active_sessions: 0,
                fresh: false,
                live_velocity: 99_999.0, // Stale velocity must NOT promote above fresh idle!
                tokens_24h: 500,
                last_activity: Some(10),
            },
        ];
        items.sort_by(compare_accounts);
        let keys: Vec<&str> = items.iter().map(|x| x.key.as_str()).collect();
        assert_eq!(
            keys,
            vec![
                "claude:hot",
                "codex:warm",
                "claude:nan",
                "codex:idle",
                "gemini:stale-fast",
            ]
        );
    }

    #[test]
    fn burn_breakdown_reconciles_unassigned_without_double_counting_and_respects_staleness() {
        let now = 1_000_000;
        let accounts = vec![
            AccountBurnInput {
                key: "claude:a".into(),
                provider: "claude".into(),
                label: "Work".into(),
                fresh: true,
                velocity: 600.0,
                tokens_24h: 60_000,
            },
            AccountBurnInput {
                key: "codex:b".into(),
                provider: "codex".into(),
                label: "Personal".into(),
                fresh: true,
                velocity: 400.0,
                tokens_24h: 40_000,
            },
        ];
        let b = burn_breakdown(&accounts, None, 2, now);
        assert_eq!(b.mode, BurnAttributionMode::LivePace);
        assert_eq!(b.freshness, BurnFreshness::Live);
        assert!((b.total_live_velocity - 1000.0).abs() < 1e-6);
        assert_eq!(b.providers.len(), 2);
        assert!((b.providers[0].share - 0.6).abs() < 1e-6);
        assert!((b.providers[1].share - 0.4).abs() < 1e-6);
        assert_eq!(b.accounts[0].label, "Work");
        assert!((b.accounts[0].bar_ratio - 1.0).abs() < 1e-6);
        assert!((b.accounts[1].bar_ratio - (400.0 / 600.0)).abs() < 1e-6);

        // Stale velocity must never show as LivePace; falls back honestly to Stale 24h share.
        let stale_accounts = vec![AccountBurnInput {
            key: "claude:a".into(),
            provider: "claude".into(),
            label: "Work".into(),
            fresh: false,
            velocity: 800.0,
            tokens_24h: 12_000,
        }];
        let s = burn_breakdown(&stale_accounts, None, 1, now);
        assert_eq!(s.freshness, BurnFreshness::Stale);
        assert_eq!(s.mode, BurnAttributionMode::Window24h);
        assert_eq!(s.total_live_velocity, 0.0);
        assert!(s.headline.contains("Stale"));
    }

    #[test]
    fn models_value_separates_priced_local_free_and_unpriced_models() {
        let m = Metrics {
            tokens_5h: 100_000,
            tokens_7d: 200_000,
            priced_tokens_7d: 150_000,
            estimated_api_5h: 1.50,
            estimated_api_7d: 4.25,
            cache_savings_5h: 0.50,
            top_models: vec![
                ModelUsage {
                    model: "claude-sonnet-5".into(),
                    tokens: 60_000,
                    turns: 12,
                },
                ModelUsage {
                    model: "ollama/qwen3-coder".into(),
                    tokens: 25_000,
                    turns: 8,
                },
                ModelUsage {
                    model: "mystery-model-x".into(),
                    tokens: 15_000,
                    turns: 4,
                },
            ],
            ..Default::default()
        };
        let proj = models_value(&m);
        assert_eq!(proj.models[0].pricing, ModelPricing::Priced);
        assert_eq!(proj.models[1].pricing, ModelPricing::LocalFree);
        assert_eq!(proj.models[2].pricing, ModelPricing::Unpriced);
        assert!((proj.net_share - 0.75).abs() < 1e-6);
        assert!((proj.savings_share - 0.25).abs() < 1e-6);
        assert!((proj.pricing_coverage.unwrap() - 0.75).abs() < 1e-6);

        // Cloud-namespaced open-weight slugs must NOT be misclassified as LocalFree.
        assert_eq!(
            classify_model("mistralai/mistral-large"),
            ModelPricing::Unpriced
        );
        assert_eq!(
            classify_model("meta-llama/llama-3.3-70b"),
            ModelPricing::Unpriced
        );
    }

    #[test]
    fn overflow_velocities_never_produce_nan_shares_or_break_dashboard_equality() {
        let now = 1_000_000;
        let accounts = vec![
            AccountBurnInput {
                key: "claude:a".into(),
                provider: "claude".into(),
                label: "Alpha".into(),
                fresh: true,
                velocity: f64::MAX,
                tokens_24h: u64::MAX,
            },
            AccountBurnInput {
                key: "claude:b".into(),
                provider: "claude".into(),
                label: "Beta".into(),
                fresh: true,
                velocity: f64::MAX,
                tokens_24h: u64::MAX,
            },
            AccountBurnInput {
                key: "codex:c".into(),
                provider: "codex".into(),
                label: "Gamma".into(),
                fresh: true,
                velocity: f64::INFINITY,
                tokens_24h: 0,
            },
        ];
        let b = burn_breakdown(&accounts, None, 3, now);
        assert_eq!(b, b.clone()); // Reflexive equality proves zero NaN values.
        assert!(b.total_live_velocity.is_finite());
        for p in &b.providers {
            assert!(p.share.is_finite() && (0.0..=1.0).contains(&p.share));
        }
        for a in &b.accounts {
            assert!(a.share.is_finite() && (0.0..=1.0).contains(&a.share));
            assert!(a.bar_ratio.is_finite() && (0.0..=1.0).contains(&a.bar_ratio));
        }
    }

    #[test]
    fn stale_snapshot_with_fresh_provider_metrics_never_reports_live_pace() {
        let now = 1_000_000;
        let stale_snap = crew::Snapshot {
            observed_at: now - 20_000, // > 15s Snapshot::fresh TTL
            providers: vec![crew::ProviderUsage {
                harness: "claude".into(),
                accounts: 1,
                metrics: Metrics {
                    observed_at: now - 20_000,
                    velocity: 4200.0,
                    tokens_24h: 50_000,
                    ..Default::default()
                },
                ..Default::default()
            }],
            ..Default::default()
        };
        let b = burn_breakdown(&[], Some(&stale_snap), 1, now);
        assert_eq!(b.freshness, BurnFreshness::Stale);
        assert_eq!(b.mode, BurnAttributionMode::Window24h);
        assert_eq!(b.total_live_velocity, 0.0);
        assert!(b.headline.contains("Stale"));
    }
}
