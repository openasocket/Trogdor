//! Normalized usage only: no prompts, answers, credentials or transcript bodies retained.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const SEC15: i64 = 15_000;
pub const MINUTE: i64 = 60_000;
pub const MIN15: i64 = 15 * MINUTE;
pub const HOUR: i64 = 60 * MINUTE;
pub const HOUR6: i64 = 6 * HOUR;
pub const DAY: i64 = 86_400_000;
pub const MAX_HISTORY_DAYS: usize = 365;
pub const BUCKETS_1H: usize = 240; // 15s × 240 = 1h
pub const BUCKETS_24H: usize = 1440; // 1m × 1440 = 24h
pub const BUCKETS_7D: usize = 672; // 15m × 672 = 7d
pub const BUCKETS_30D: usize = 720; // 1h × 720 = 30d
pub const BUCKETS_90D: usize = 360; // 6h × 360 = 90d
pub const BUCKETS_1Y: usize = 365; // 1d × 365 = 1y
const MAX_ROLLUP_MODELS: usize = 32;
const MAX_WINDOW_MODELS: usize = 16;

/// Sanitize floating-point rates and USD estimates at the shared analytics boundary.
pub fn finite_non_neg(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 { v } else { 0.0 }
}

fn sat_add_f64(a: f64, b: f64) -> f64 {
    let s = finite_non_neg(a) + finite_non_neg(b);
    if s.is_finite() { s } else { f64::MAX }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Timeframe {
    #[default]
    Hour1,
    Hours24,
    Days7,
    Days30,
    Days90,
    Year1,
}

impl Timeframe {
    pub const ALL: [Self; 6] = [
        Self::Hour1,
        Self::Hours24,
        Self::Days7,
        Self::Days30,
        Self::Days90,
        Self::Year1,
    ];

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Hour1 => "1h",
            Self::Hours24 => "24h",
            Self::Days7 => "7d",
            Self::Days30 => "30d",
            Self::Days90 => "90d",
            Self::Year1 => "1y",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Hour1 => "Last hour",
            Self::Hours24 => "Last 24 hours",
            Self::Days7 => "Last 7 days",
            Self::Days30 => "Last 30 days",
            Self::Days90 => "Last 90 days",
            Self::Year1 => "Last 12 months",
        }
    }

    pub fn span_days(self) -> u16 {
        match self {
            Self::Hour1 | Self::Hours24 => 1,
            Self::Days7 => 7,
            Self::Days30 => 30,
            Self::Days90 => 90,
            Self::Year1 => 365,
        }
    }

    pub fn is_realtime(self) -> bool {
        matches!(self, Self::Hour1 | Self::Hours24)
    }
}

impl std::fmt::Display for Timeframe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.short_label())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// A subset of output, never added to the total again.
    pub reasoning: u64,
}
impl Tokens {
    pub fn total(&self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_write)
    }
    pub fn add(&mut self, rhs: &Self) {
        self.input = self.input.saturating_add(rhs.input);
        self.output = self.output.saturating_add(rhs.output);
        self.cache_read = self.cache_read.saturating_add(rhs.cache_read);
        self.cache_write = self.cache_write.saturating_add(rhs.cache_write);
        self.reasoning = self.reasoning.saturating_add(rhs.reasoning);
    }
    pub fn max(&mut self, rhs: &Self) {
        self.input = self.input.max(rhs.input);
        self.output = self.output.max(rhs.output);
        self.cache_read = self.cache_read.max(rhs.cache_read);
        self.cache_write = self.cache_write.max(rhs.cache_write);
        self.reasoning = self.reasoning.max(rhs.reasoning);
    }
    pub fn cache_hit(&self) -> Option<f64> {
        let all = self
            .input
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_write);
        (all > 0).then(|| 100. * self.cache_read as f64 / all as f64)
    }
}

#[derive(Clone, Debug)]
pub struct Sample {
    pub at: i64,
    pub model: String,
    pub session: String,
    pub tokens: Tokens,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ModelUsage {
    pub model: String,
    pub tokens: u64,
    pub turns: u64,
}

/// Bounded cold-tier daily rollup for historical transcripts (8d..=365d),
/// preserving 24 hourly token buckets so 30d (1h) and 90d (6h) views retain sub-day resolution.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DailyRollup {
    pub tokens: Tokens,
    pub turns: u64,
    pub sessions: usize,
    pub estimated_api_usd: f64,
    pub cache_savings_usd: f64,
    pub priced_tokens: u64,
    pub by_model: BTreeMap<String, ModelUsage>,
    #[serde(default)]
    pub hourly: [u64; 24],
}

impl DailyRollup {
    pub fn fold_sample(&mut self, s: &Sample, new_session: bool) {
        self.fold_delta_at(s.at, &s.model, &s.tokens, true, new_session);
    }

    pub fn fold_delta(&mut self, model: &str, delta: &Tokens, count_turn: bool, new_session: bool) {
        self.fold_delta_inner(None, model, delta, count_turn, new_session);
    }

    pub fn fold_delta_at(
        &mut self,
        at: i64,
        model: &str,
        delta: &Tokens,
        count_turn: bool,
        new_session: bool,
    ) {
        let hour_idx = at.div_euclid(HOUR).rem_euclid(24) as usize;
        self.fold_delta_inner(Some(hour_idx), model, delta, count_turn, new_session);
    }

    fn fold_delta_inner(
        &mut self,
        hour_idx: Option<usize>,
        model: &str,
        delta: &Tokens,
        count_turn: bool,
        new_session: bool,
    ) {
        let n = delta.total();
        if n == 0 && !count_turn && !new_session {
            return;
        }
        self.tokens.add(delta);
        if let Some(h) = hour_idx.filter(|&h| h < 24) {
            self.hourly[h] = self.hourly[h].saturating_add(n);
        }
        if count_turn {
            self.turns = self.turns.saturating_add(1);
        }
        if new_session {
            self.sessions = self.sessions.saturating_add(1);
        }
        if n == 0 {
            return;
        }
        let (cost, saved) = crate::valuation::compute_cost_and_cache_savings(
            model,
            delta.input,
            delta.output,
            delta.cache_read,
            delta.cache_write,
        );
        self.estimated_api_usd = sat_add_f64(self.estimated_api_usd, cost);
        self.cache_savings_usd = sat_add_f64(self.cache_savings_usd, saved);
        if crate::valuation::model_rates_per_m(model).is_some() {
            self.priced_tokens = self.priced_tokens.saturating_add(n);
        }
        if self.by_model.contains_key(model) || self.by_model.len() < MAX_ROLLUP_MODELS {
            let entry = self
                .by_model
                .entry(model.to_string())
                .or_insert_with(|| ModelUsage {
                    model: model.to_string(),
                    ..Default::default()
                });
            entry.tokens = entry.tokens.saturating_add(n);
            if count_turn {
                entry.turns = entry.turns.saturating_add(1);
            }
        } else {
            let entry = self
                .by_model
                .entry("Other models".into())
                .or_insert_with(|| ModelUsage {
                    model: "Other models".into(),
                    ..Default::default()
                });
            entry.tokens = entry.tokens.saturating_add(n);
            if count_turn {
                entry.turns = entry.turns.saturating_add(1);
            }
        }
    }

    pub fn merge(&mut self, rhs: &Self) {
        self.tokens.add(&rhs.tokens);
        self.turns = self.turns.saturating_add(rhs.turns);
        self.sessions = self.sessions.saturating_add(rhs.sessions);
        self.estimated_api_usd = sat_add_f64(self.estimated_api_usd, rhs.estimated_api_usd);
        self.cache_savings_usd = sat_add_f64(self.cache_savings_usd, rhs.cache_savings_usd);
        self.priced_tokens = self.priced_tokens.saturating_add(rhs.priced_tokens);
        for (dst, src) in self.hourly.iter_mut().zip(rhs.hourly) {
            *dst = dst.saturating_add(src);
        }
        for (name, mu) in &rhs.by_model {
            let key = if self.by_model.contains_key(name) || self.by_model.len() < MAX_ROLLUP_MODELS
            {
                name.clone()
            } else {
                "Other models".to_string()
            };
            let entry = self
                .by_model
                .entry(key.clone())
                .or_insert_with(|| ModelUsage {
                    model: key,
                    ..Default::default()
                });
            entry.tokens = entry.tokens.saturating_add(mu.tokens);
            entry.turns = entry.turns.saturating_add(mu.turns);
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowSummary {
    pub tokens: u64,
    pub previous_tokens: Option<u64>,
    pub composition: Tokens,
    pub estimated_api_usd: f64,
    pub cache_savings_usd: f64,
    pub priced_tokens: u64,
    pub turns: u64,
    pub sessions: usize,
    pub top_models: Vec<ModelUsage>,
}

impl WindowSummary {
    pub fn cache_hit(&self) -> Option<f64> {
        self.composition.cache_hit()
    }

    fn combine_into(&mut self, rhs: &Self) {
        self.tokens = self.tokens.saturating_add(rhs.tokens);
        self.previous_tokens = match (self.previous_tokens, rhs.previous_tokens) {
            (Some(a), Some(b)) => Some(a.saturating_add(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        self.composition.add(&rhs.composition);
        self.estimated_api_usd = sat_add_f64(self.estimated_api_usd, rhs.estimated_api_usd);
        self.cache_savings_usd = sat_add_f64(self.cache_savings_usd, rhs.cache_savings_usd);
        self.priced_tokens = self.priced_tokens.saturating_add(rhs.priced_tokens);
        self.turns = self.turns.saturating_add(rhs.turns);
        self.sessions = self.sessions.saturating_add(rhs.sessions);
        let mut merged: BTreeMap<String, ModelUsage> = BTreeMap::new();
        for m in self.top_models.iter().chain(&rhs.top_models) {
            let e = merged.entry(m.model.clone()).or_insert_with(|| ModelUsage {
                model: m.model.clone(),
                ..Default::default()
            });
            e.tokens = e.tokens.saturating_add(m.tokens);
            e.turns = e.turns.saturating_add(m.turns);
        }
        let mut list: Vec<_> = merged.into_values().collect();
        list.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.model.cmp(&b.model)));
        list.truncate(MAX_WINDOW_MODELS);
        self.top_models = list;
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TimeframeMetrics {
    pub h1: WindowSummary,
    pub h24: WindowSummary,
    pub d7: WindowSummary,
    pub d30: WindowSummary,
    pub d90: WindowSummary,
    pub y1: WindowSummary,
}

impl TimeframeMetrics {
    pub fn get(&self, tf: Timeframe) -> &WindowSummary {
        match tf {
            Timeframe::Hour1 => &self.h1,
            Timeframe::Hours24 => &self.h24,
            Timeframe::Days7 => &self.d7,
            Timeframe::Days30 => &self.d30,
            Timeframe::Days90 => &self.d90,
            Timeframe::Year1 => &self.y1,
        }
    }

    fn combine_into(&mut self, rhs: &Self) {
        self.h1.combine_into(&rhs.h1);
        self.h24.combine_into(&rhs.h24);
        self.d7.combine_into(&rhs.d7);
        self.d30.combine_into(&rhs.d30);
        self.d90.combine_into(&rhs.d90);
        self.y1.combine_into(&rhs.y1);
    }
}

#[derive(Default)]
struct WindowAccum {
    tokens: u64,
    previous_tokens: u64,
    has_prior_data: bool,
    composition: Tokens,
    estimated_api_usd: f64,
    cache_savings_usd: f64,
    priced_tokens: u64,
    turns: u64,
    sessions: BTreeSet<String>,
    rollup_sessions: usize,
    models: BTreeMap<String, ModelUsage>,
}

impl WindowAccum {
    fn add_sample(&mut self, s: &Sample, n: u64, cost: f64, saved: f64, priced: bool) {
        self.tokens = self.tokens.saturating_add(n);
        self.composition.add(&s.tokens);
        self.estimated_api_usd = sat_add_f64(self.estimated_api_usd, cost);
        self.cache_savings_usd = sat_add_f64(self.cache_savings_usd, saved);
        if priced {
            self.priced_tokens = self.priced_tokens.saturating_add(n);
        }
        self.turns = self.turns.saturating_add(1);
        if !s.session.is_empty() {
            self.sessions.insert(s.session.clone());
        }
        let key = if self.models.contains_key(&s.model) || self.models.len() < MAX_ROLLUP_MODELS {
            s.model.clone()
        } else {
            "Other models".to_string()
        };
        let m = self
            .models
            .entry(key.clone())
            .or_insert_with(|| ModelUsage {
                model: key,
                ..Default::default()
            });
        m.tokens = m.tokens.saturating_add(n);
        m.turns = m.turns.saturating_add(1);
    }

    fn add_rollup(&mut self, r: &DailyRollup) {
        let n = r.tokens.total();
        if n == 0 {
            return;
        }
        self.tokens = self.tokens.saturating_add(n);
        self.composition.add(&r.tokens);
        self.estimated_api_usd = sat_add_f64(self.estimated_api_usd, r.estimated_api_usd);
        self.cache_savings_usd = sat_add_f64(self.cache_savings_usd, r.cache_savings_usd);
        self.priced_tokens = self.priced_tokens.saturating_add(r.priced_tokens);
        self.turns = self.turns.saturating_add(r.turns);
        self.rollup_sessions = self.rollup_sessions.saturating_add(r.sessions);
        for (name, mu) in &r.by_model {
            let m = self
                .models
                .entry(name.clone())
                .or_insert_with(|| ModelUsage {
                    model: name.clone(),
                    ..Default::default()
                });
            m.tokens = m.tokens.saturating_add(mu.tokens);
            m.turns = m.turns.saturating_add(mu.turns);
        }
    }

    fn finish(self, always_report_prior: bool, prior_covered: bool) -> WindowSummary {
        let mut top_models: Vec<_> = self.models.into_values().collect();
        top_models.sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.model.cmp(&b.model)));
        top_models.truncate(MAX_WINDOW_MODELS);
        WindowSummary {
            tokens: self.tokens,
            previous_tokens: if always_report_prior || self.has_prior_data || prior_covered {
                Some(self.previous_tokens)
            } else {
                None
            },
            composition: self.composition,
            estimated_api_usd: self.estimated_api_usd,
            cache_savings_usd: self.cache_savings_usd,
            priced_tokens: self.priced_tokens,
            turns: self.turns,
            sessions: self.sessions.len().saturating_add(self.rollup_sessions),
            top_models,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Metrics {
    /// Time represented by the rolling windows, not the observer's latest poll.
    #[serde(default)]
    pub observed_at: i64,
    #[serde(default)]
    pub from_crew: bool,
    pub tokens_1m: u64,
    pub previous_1m: u64,
    pub tokens_1h: u64,
    pub previous_1h: u64,
    pub tokens_5h: u64,
    pub previous_5h: u64,
    pub tokens_24h: u64,
    pub previous_24h: u64,
    pub tokens_7d: u64,
    pub composition_5h: Tokens,
    pub velocity: f64,
    pub tokens_per_second: f64,
    pub minute_burn: Vec<u64>,
    pub daily_burn: Vec<u64>,
    pub estimated_api_5h: f64,
    pub estimated_api_7d: f64,
    pub cache_savings_5h: f64,
    pub priced_tokens_7d: u64,
    pub turns_5h: usize,
    pub sessions_5h: usize,
    pub last_activity: Option<i64>,
    pub top_models: Vec<ModelUsage>,
    /// Maximum history horizon supported by this data source (365 for local scanner, 7 for Crew).
    #[serde(default)]
    pub max_horizon_days: u16,
    /// Earliest activity timestamp (ms) observed across local logs/rollups.
    #[serde(default)]
    pub earliest_activity: Option<i64>,
    /// 24 hourly buckets (oldest -> newest) retained for backward compatibility.
    #[serde(default)]
    pub hourly_burn_24h: Vec<u64>,
    /// 240 fixed wall-clock 15-second buckets (oldest -> newest) for the 1h view.
    #[serde(default)]
    pub burn_15s_1h: Vec<u64>,
    /// 1,440 fixed wall-clock 1-minute buckets (oldest -> newest) for the 24h view.
    #[serde(default)]
    pub minute_burn_24h: Vec<u64>,
    /// 672 fixed wall-clock 15-minute buckets (oldest -> newest) for the 7d view.
    #[serde(default)]
    pub burn_15m_7d: Vec<u64>,
    /// 720 fixed wall-clock 1-hour buckets (oldest -> newest) for the 30d view.
    #[serde(default)]
    pub burn_1h_30d: Vec<u64>,
    /// 360 fixed wall-clock 6-hour buckets (oldest -> newest) for the 90d view.
    #[serde(default)]
    pub burn_6h_90d: Vec<u64>,
    /// 365 daily buckets (oldest -> newest) for the 1y chart and fallback daily totals.
    #[serde(default)]
    pub daily_burn_365d: Vec<u64>,
    /// Per-timeframe summaries (1h, 24h, 7d, 30d, 90d, 1y).
    #[serde(default)]
    pub windows: TimeframeMetrics,
}

/// Observed historical peak token burns across all tracked horizons derived from local rollups.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ObservedBurnPeaks {
    pub peak_minute: (u64, i64),
    pub peak_hour: (u64, i64),
    pub peak_day: (u64, i64),
    pub peak_week: (u64, i64),
    pub peak_month: (u64, i64),
    pub longest_streak_days: u32,
    pub active_days: u32,
}

fn best_window_sum(series: &[u64], window: usize, step_ms: i64, anchor_ms: i64) -> (u64, i64) {
    if series.is_empty() || window == 0 {
        return (0, 0);
    }
    let w = window.min(series.len());
    let mut sum: u64 = series[..w].iter().copied().fold(0u64, u64::saturating_add);
    let mut best_sum = sum;
    let mut best_end_idx = w - 1;
    for end in w..series.len() {
        sum = sum
            .saturating_sub(series[end - w])
            .saturating_add(series[end]);
        if sum > best_sum {
            best_sum = sum;
            best_end_idx = end;
        }
    }
    if best_sum == 0 {
        return (0, 0);
    }
    let steps_ago = (series.len() - 1 - best_end_idx) as i64;
    let ts = anchor_ms
        .saturating_sub(steps_ago.saturating_mul(step_ms))
        .max(0);
    (best_sum, ts)
}

impl Metrics {
    /// Compute observed historical peak burns per minute, hour, day, 7-day week, and 30-day month
    /// plus longest consecutive active coding streak directly from observed local bucket arrays.
    pub fn observed_burn_peaks(&self, now: i64) -> ObservedBurnPeaks {
        let anchor = if self.observed_at > 0 {
            self.observed_at
        } else {
            now.max(0)
        };
        let min_series = if !self.minute_burn_24h.is_empty() {
            &self.minute_burn_24h
        } else {
            &self.minute_burn
        };
        let mut peak_minute = best_window_sum(min_series, 1, MINUTE, anchor);
        if self.tokens_1m > peak_minute.0 {
            peak_minute = (self.tokens_1m, anchor);
        }

        let hour_series = if !self.burn_1h_30d.is_empty() {
            &self.burn_1h_30d
        } else {
            &self.hourly_burn_24h
        };
        let mut peak_hour = best_window_sum(hour_series, 1, HOUR, anchor);
        if self.tokens_1h > peak_hour.0 {
            peak_hour = (self.tokens_1h, anchor);
        }

        let day_series = if !self.daily_burn_365d.is_empty() {
            &self.daily_burn_365d
        } else {
            &self.daily_burn
        };
        let mut peak_day = best_window_sum(day_series, 1, DAY, anchor);
        if self.tokens_24h > peak_day.0 {
            peak_day = (self.tokens_24h, anchor);
        }
        let mut peak_week = best_window_sum(day_series, 7, DAY, anchor);
        if self.tokens_7d > peak_week.0 {
            peak_week = (self.tokens_7d, anchor);
        }
        let mut peak_month = best_window_sum(day_series, 30, DAY, anchor);
        if self.windows.d30.tokens > peak_month.0 {
            peak_month = (self.windows.d30.tokens, anchor);
        }

        let mut longest_streak = 0u32;
        let mut current_run = 0u32;
        let mut active_days = 0u32;
        for &tok in day_series {
            if tok > 0 {
                active_days = active_days.saturating_add(1);
                current_run = current_run.saturating_add(1);
                longest_streak = longest_streak.max(current_run);
            } else {
                current_run = 0;
            }
        }

        ObservedBurnPeaks {
            peak_minute,
            peak_hour,
            peak_day,
            peak_week,
            peak_month,
            longest_streak_days: longest_streak,
            active_days,
        }
    }

    pub fn from_samples<'a>(samples: impl Iterator<Item = &'a Sample>, now: i64) -> Self {
        Self::from_samples_and_rollups(samples, std::iter::empty(), now)
    }

    pub fn from_samples_and_rollups<'a>(
        samples: impl Iterator<Item = &'a Sample>,
        rollups: impl Iterator<Item = (i64, &'a DailyRollup)>,
        now: i64,
    ) -> Self {
        let mut m = Self {
            observed_at: now,
            minute_burn: vec![0; 60],
            daily_burn: vec![0; 7],
            hourly_burn_24h: vec![0; 24],
            burn_15s_1h: vec![0; BUCKETS_1H],
            minute_burn_24h: vec![0; BUCKETS_24H],
            burn_15m_7d: vec![0; BUCKETS_7D],
            burn_1h_30d: vec![0; BUCKETS_30D],
            burn_6h_90d: vec![0; BUCKETS_90D],
            daily_burn_365d: vec![0; MAX_HISTORY_DAYS],
            max_horizon_days: MAX_HISTORY_DAYS as u16,
            ..Self::default()
        };
        let mut sessions_5h = BTreeSet::new();
        let mut models_5h: BTreeMap<String, ModelUsage> = BTreeMap::new();
        let mut w_1h = WindowAccum::default();
        let mut w_24h = WindowAccum::default();
        let mut w_7d = WindowAccum::default();
        let mut w_30d = WindowAccum::default();
        let mut w_90d = WindowAccum::default();
        let mut w_1y = WindowAccum::default();
        let mut recent = 0u64;
        let mut five = 0u64;
        let mut oldest_15 = now;
        let mut oldest_5 = now;
        let today_bucket = now.div_euclid(DAY);
        let cur_hour6 = now.div_euclid(HOUR6);
        let cur_hour = now.div_euclid(HOUR);
        let cur_min15 = now.div_euclid(MIN15);
        let cur_minute = now.div_euclid(MINUTE);
        let cur_sec15 = now.div_euclid(SEC15);

        for s in samples {
            if s.at > now.saturating_add(5_000) {
                continue;
            }
            let age = now.saturating_sub(s.at).max(0);
            if age >= MAX_HISTORY_DAYS as i64 * DAY {
                continue;
            }
            let n = s.tokens.total();
            if n == 0 {
                continue;
            }
            let (cost, saved) = crate::valuation::compute_cost_and_cache_savings(
                &s.model,
                s.tokens.input,
                s.tokens.output,
                s.tokens.cache_read,
                s.tokens.cache_write,
            );
            let priced = crate::valuation::model_rates_per_m(&s.model).is_some();

            m.last_activity = Some(m.last_activity.unwrap_or(0).max(s.at));
            m.earliest_activity = Some(m.earliest_activity.map_or(s.at, |e| e.min(s.at)));

            // Wall-clock aligned buckets: once a minute/hour/day closes, its token count
            // never splits, merges, or replots as `now` advances within the next period.
            let day_bucket_age = today_bucket.saturating_sub(s.at.div_euclid(DAY)).max(0) as usize;
            if day_bucket_age < MAX_HISTORY_DAYS {
                let idx = MAX_HISTORY_DAYS - 1 - day_bucket_age;
                m.daily_burn_365d[idx] = m.daily_burn_365d[idx].saturating_add(n);
            }
            if day_bucket_age < 7 {
                let day = 6 - day_bucket_age;
                m.daily_burn[day] = m.daily_burn[day].saturating_add(n);
            }
            let hour6_bucket_age = cur_hour6.saturating_sub(s.at.div_euclid(HOUR6)).max(0) as usize;
            if hour6_bucket_age < BUCKETS_90D {
                let idx = BUCKETS_90D - 1 - hour6_bucket_age;
                m.burn_6h_90d[idx] = m.burn_6h_90d[idx].saturating_add(n);
            }
            let hour_bucket_age = cur_hour.saturating_sub(s.at.div_euclid(HOUR)).max(0) as usize;
            if hour_bucket_age < 24 {
                let hi = 23 - hour_bucket_age;
                m.hourly_burn_24h[hi] = m.hourly_burn_24h[hi].saturating_add(n);
            }
            if hour_bucket_age < BUCKETS_30D {
                let idx = BUCKETS_30D - 1 - hour_bucket_age;
                m.burn_1h_30d[idx] = m.burn_1h_30d[idx].saturating_add(n);
            }
            let min15_bucket_age = cur_min15.saturating_sub(s.at.div_euclid(MIN15)).max(0) as usize;
            if min15_bucket_age < BUCKETS_7D {
                let idx = BUCKETS_7D - 1 - min15_bucket_age;
                m.burn_15m_7d[idx] = m.burn_15m_7d[idx].saturating_add(n);
            }
            let min_bucket_age = cur_minute.saturating_sub(s.at.div_euclid(MINUTE)).max(0) as usize;
            if min_bucket_age < 60 {
                let mi = 59 - min_bucket_age;
                m.minute_burn[mi] = m.minute_burn[mi].saturating_add(n);
            }
            if min_bucket_age < BUCKETS_24H {
                let mi24 = BUCKETS_24H - 1 - min_bucket_age;
                m.minute_burn_24h[mi24] = m.minute_burn_24h[mi24].saturating_add(n);
            }
            let sec15_bucket_age = cur_sec15.saturating_sub(s.at.div_euclid(SEC15)).max(0) as usize;
            if sec15_bucket_age < BUCKETS_1H {
                let idx = BUCKETS_1H - 1 - sec15_bucket_age;
                m.burn_15s_1h[idx] = m.burn_15s_1h[idx].saturating_add(n);
            }

            w_1y.add_sample(s, n, cost, saved, priced);
            if age < 90 * DAY {
                w_90d.add_sample(s, n, cost, saved, priced);
            } else if age < 180 * DAY {
                w_90d.previous_tokens = w_90d.previous_tokens.saturating_add(n);
                w_90d.has_prior_data = true;
            }
            if age < 30 * DAY {
                w_30d.add_sample(s, n, cost, saved, priced);
            } else if age < 60 * DAY {
                w_30d.previous_tokens = w_30d.previous_tokens.saturating_add(n);
                w_30d.has_prior_data = true;
            }
            if age < 7 * DAY {
                m.tokens_7d = m.tokens_7d.saturating_add(n);
                m.estimated_api_7d = sat_add_f64(m.estimated_api_7d, cost);
                if priced {
                    m.priced_tokens_7d = m.priced_tokens_7d.saturating_add(n);
                }
                w_7d.add_sample(s, n, cost, saved, priced);
            } else if age < 14 * DAY {
                w_7d.previous_tokens = w_7d.previous_tokens.saturating_add(n);
                w_7d.has_prior_data = true;
            }
            if age < MINUTE {
                m.tokens_1m = m.tokens_1m.saturating_add(n);
            } else if age < 2 * MINUTE {
                m.previous_1m = m.previous_1m.saturating_add(n);
            }
            if age < 60 * MINUTE {
                m.tokens_1h = m.tokens_1h.saturating_add(n);
                w_1h.add_sample(s, n, cost, saved, priced);
            } else if age < 120 * MINUTE {
                m.previous_1h = m.previous_1h.saturating_add(n);
                w_1h.previous_tokens = w_1h.previous_tokens.saturating_add(n);
                w_1h.has_prior_data = true;
            }
            if age < 300 * MINUTE {
                m.tokens_5h = m.tokens_5h.saturating_add(n);
                m.estimated_api_5h = sat_add_f64(m.estimated_api_5h, cost);
                m.cache_savings_5h = sat_add_f64(m.cache_savings_5h, saved);
                m.composition_5h.add(&s.tokens);
                m.turns_5h += 1;
                sessions_5h.insert(&s.session);
                let mkey =
                    if models_5h.contains_key(&s.model) || models_5h.len() < MAX_ROLLUP_MODELS {
                        s.model.clone()
                    } else {
                        "Other models".to_string()
                    };
                let model = models_5h.entry(mkey.clone()).or_insert_with(|| ModelUsage {
                    model: mkey,
                    ..Default::default()
                });
                model.tokens = model.tokens.saturating_add(n);
                model.turns += 1;
            } else if age < 600 * MINUTE {
                m.previous_5h = m.previous_5h.saturating_add(n);
            }
            if age < DAY {
                m.tokens_24h = m.tokens_24h.saturating_add(n);
                w_24h.add_sample(s, n, cost, saved, priced);
            } else if age < 2 * DAY {
                m.previous_24h = m.previous_24h.saturating_add(n);
                w_24h.previous_tokens = w_24h.previous_tokens.saturating_add(n);
                w_24h.has_prior_data = true;
            }
            if age < 15 * MINUTE {
                recent = recent.saturating_add(n);
                oldest_15 = oldest_15.min(s.at);
            }
            if age < 5 * MINUTE {
                five = five.saturating_add(n);
                oldest_5 = oldest_5.min(s.at);
            }
        }

        // Fold cold-tier historical daily rollups (8d..=365d) without touching hot velocity/5h.
        for (day_bucket, rollup) in rollups {
            let n = rollup.tokens.total();
            if n == 0 {
                continue;
            }
            let Some(day_age) = today_bucket.checked_sub(day_bucket) else {
                continue;
            };
            if day_age < 0 || day_age >= MAX_HISTORY_DAYS as i64 {
                continue;
            }
            let day_age_usize = day_age as usize;
            let approx_ms = day_bucket.saturating_mul(DAY).saturating_add(DAY / 2);
            m.earliest_activity = Some(m.earliest_activity.map_or(approx_ms, |e| e.min(approx_ms)));
            m.last_activity = Some(m.last_activity.map_or(approx_ms, |l| l.max(approx_ms)));
            let idx = MAX_HISTORY_DAYS - 1 - day_age_usize;
            m.daily_burn_365d[idx] = m.daily_burn_365d[idx].saturating_add(n);
            let has_hourly = rollup.hourly.iter().any(|&v| v > 0);
            if has_hourly {
                for (h, &hv) in rollup.hourly.iter().enumerate() {
                    if hv == 0 {
                        continue;
                    }
                    let abs_hour = day_bucket.saturating_mul(24).saturating_add(h as i64);
                    if let Some(h_age) = cur_hour.checked_sub(abs_hour)
                        && (0..BUCKETS_30D as i64).contains(&h_age)
                    {
                        let bi = BUCKETS_30D - 1 - h_age as usize;
                        m.burn_1h_30d[bi] = m.burn_1h_30d[bi].saturating_add(hv);
                    }
                    let abs_h6 = abs_hour.div_euclid(6);
                    if let Some(h6_age) = cur_hour6.checked_sub(abs_h6)
                        && (0..BUCKETS_90D as i64).contains(&h6_age)
                    {
                        let bi = BUCKETS_90D - 1 - h6_age as usize;
                        m.burn_6h_90d[bi] = m.burn_6h_90d[bi].saturating_add(hv);
                    }
                }
            } else {
                // Legacy rollup without hourly breakdown: place at midday UTC so totals stay exact.
                let abs_hour = day_bucket.saturating_mul(24).saturating_add(12);
                if let Some(h_age) = cur_hour.checked_sub(abs_hour)
                    && (0..BUCKETS_30D as i64).contains(&h_age)
                {
                    let bi = BUCKETS_30D - 1 - h_age as usize;
                    m.burn_1h_30d[bi] = m.burn_1h_30d[bi].saturating_add(n);
                }
                let abs_h6 = abs_hour.div_euclid(6);
                if let Some(h6_age) = cur_hour6.checked_sub(abs_h6)
                    && (0..BUCKETS_90D as i64).contains(&h6_age)
                {
                    let bi = BUCKETS_90D - 1 - h6_age as usize;
                    m.burn_6h_90d[bi] = m.burn_6h_90d[bi].saturating_add(n);
                }
            }
            w_1y.add_rollup(rollup);
            if day_age_usize < 90 {
                w_90d.add_rollup(rollup);
            } else if day_age_usize < 180 {
                w_90d.previous_tokens = w_90d.previous_tokens.saturating_add(n);
                w_90d.has_prior_data = true;
            }
            if day_age_usize < 30 {
                w_30d.add_rollup(rollup);
            } else if day_age_usize < 60 {
                w_30d.previous_tokens = w_30d.previous_tokens.saturating_add(n);
                w_30d.has_prior_data = true;
            }
            if day_age_usize < 7 {
                m.tokens_7d = m.tokens_7d.saturating_add(n);
                m.estimated_api_7d = sat_add_f64(m.estimated_api_7d, rollup.estimated_api_usd);
                m.priced_tokens_7d = m.priced_tokens_7d.saturating_add(rollup.priced_tokens);
                let day = 6 - day_age_usize;
                m.daily_burn[day] = m.daily_burn[day].saturating_add(n);
                w_7d.add_rollup(rollup);
            } else if day_age_usize < 14 {
                w_7d.previous_tokens = w_7d.previous_tokens.saturating_add(n);
                w_7d.has_prior_data = true;
            }
        }

        m.velocity = recent as f64 / ((now - oldest_15) as f64 / MINUTE as f64).clamp(1., 15.);
        m.tokens_per_second = if five > 0 {
            five as f64 / ((now - oldest_5) as f64 / 1000.).clamp(15., 300.)
        } else {
            0.
        };
        m.sessions_5h = sessions_5h.len();
        m.top_models = models_5h.into_values().collect();
        m.top_models
            .sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.model.cmp(&b.model)));
        m.top_models.truncate(MAX_WINDOW_MODELS);

        let observed_ms = m.earliest_activity.map(|e| now.saturating_sub(e).max(0));
        m.windows = TimeframeMetrics {
            h1: w_1h.finish(true, true),
            h24: w_24h.finish(true, true),
            d7: w_7d.finish(false, observed_ms.is_some_and(|d| d >= 7 * DAY)),
            d30: w_30d.finish(false, observed_ms.is_some_and(|d| d >= 30 * DAY)),
            d90: w_90d.finish(false, observed_ms.is_some_and(|d| d >= 90 * DAY)),
            y1: w_1y.finish(false, false),
        };

        m
    }

    pub fn window(&self, tf: Timeframe) -> &WindowSummary {
        self.windows.get(tf)
    }

    /// High-resolution series buckets for the requested timeframe (oldest -> newest).
    /// Falls back cleanly to legacy/Crew coarser vectors only when a snapshot has no high-res buckets.
    pub fn series(&self, tf: Timeframe) -> Vec<u64> {
        let daily_365 = if self.daily_burn_365d.len() == MAX_HISTORY_DAYS {
            &self.daily_burn_365d
        } else {
            &self.daily_burn
        };
        match tf {
            Timeframe::Hour1 => {
                if self.burn_15s_1h.len() == BUCKETS_1H
                    && (!self.from_crew || self.burn_15s_1h.iter().any(|&v| v > 0))
                {
                    self.burn_15s_1h.clone()
                } else if !self.minute_burn.is_empty()
                    && (self.from_crew || self.minute_burn.iter().any(|&v| v > 0))
                {
                    tail_padded(&self.minute_burn, 60)
                } else {
                    tail_padded(&self.burn_15s_1h, BUCKETS_1H)
                }
            }
            Timeframe::Hours24 => tail_padded(&self.minute_burn_24h, BUCKETS_24H),
            Timeframe::Days7 => {
                if self.burn_15m_7d.len() == BUCKETS_7D
                    && (!self.from_crew || self.burn_15m_7d.iter().any(|&v| v > 0))
                {
                    self.burn_15m_7d.clone()
                } else if self.daily_burn.iter().any(|&v| v > 0) || self.from_crew {
                    if self.daily_burn.len() == 7 {
                        self.daily_burn.clone()
                    } else {
                        tail_padded(daily_365, 7)
                    }
                } else {
                    tail_padded(&self.burn_15m_7d, BUCKETS_7D)
                }
            }
            Timeframe::Days30 => {
                if self.burn_1h_30d.len() == BUCKETS_30D
                    && (!self.from_crew || self.burn_1h_30d.iter().any(|&v| v > 0))
                {
                    self.burn_1h_30d.clone()
                } else if daily_365.iter().rev().take(30).any(|&v| v > 0) || self.from_crew {
                    tail_padded(daily_365, 30)
                } else {
                    tail_padded(&self.burn_1h_30d, BUCKETS_30D)
                }
            }
            Timeframe::Days90 => {
                if self.burn_6h_90d.len() == BUCKETS_90D
                    && (!self.from_crew || self.burn_6h_90d.iter().any(|&v| v > 0))
                {
                    self.burn_6h_90d.clone()
                } else if daily_365.iter().rev().take(90).any(|&v| v > 0) || self.from_crew {
                    tail_padded(daily_365, 90)
                } else {
                    tail_padded(&self.burn_6h_90d, BUCKETS_90D)
                }
            }
            Timeframe::Year1 => tail_padded(daily_365, BUCKETS_1Y),
        }
    }

    /// Number of days spanned by the earliest observed activity (at least 1 if any activity exists).
    pub fn observed_days(&self, now: i64) -> Option<u16> {
        let earliest = self.earliest_activity?;
        let age_days = (now.saturating_sub(earliest).max(0) / DAY) + 1;
        let cap = if self.max_horizon_days > 0 {
            self.max_horizon_days as i64
        } else {
            MAX_HISTORY_DAYS as i64
        };
        Some(age_days.clamp(1, cap) as u16)
    }

    /// Effective history horizon cap (365 for local scanner, 7 for Crew-only telemetry).
    pub fn effective_horizon_days(&self) -> u16 {
        if self.max_horizon_days > 0 {
            self.max_horizon_days
        } else if self.from_crew {
            7
        } else {
            MAX_HISTORY_DAYS as u16
        }
    }

    /// When `tf` has no attributed model rows, find the narrowest wider timeframe that DOES
    /// have attributed model usage so the UI can offer a truthful one-click timeframe switch.
    pub fn nearest_nonempty_models_window(&self, tf: Timeframe) -> Option<(Timeframe, usize, u64)> {
        let start = Timeframe::ALL.iter().position(|&t| t == tf)?;
        for &candidate in &Timeframe::ALL[start + 1..] {
            let w = self.window(candidate);
            let positive_count = w.top_models.iter().filter(|m| m.tokens > 0).count();
            if positive_count > 0 {
                let tok = w.tokens.max(
                    w.top_models
                        .iter()
                        .map(|m| m.tokens)
                        .fold(0u64, u64::saturating_add),
                );
                return Some((candidate, positive_count, tok));
            }
        }
        None
    }

    pub fn cache_hit(&self) -> Option<f64> {
        self.composition_5h.cache_hit()
    }

    pub fn fresh(&self, now: i64) -> bool {
        self.observed_at > 0 && now >= self.observed_at && now - self.observed_at < 120_000
    }

    /// Combine disjoint account/provider observations, never logs plus their exported counters.
    pub fn combine<'a>(parts: impl Iterator<Item = &'a Self>) -> Self {
        let mut total = Self::default();
        let mut models: BTreeMap<String, ModelUsage> = BTreeMap::new();
        for m in parts {
            if m.observed_at > 0 {
                total.observed_at = if total.observed_at == 0 {
                    m.observed_at
                } else {
                    total.observed_at.min(m.observed_at)
                };
            }
            total.from_crew |= m.from_crew;
            if m.last_activity.is_some() || m.tokens_7d > 0 {
                let h = m.effective_horizon_days();
                total.max_horizon_days = if total.max_horizon_days == 0 {
                    h
                } else {
                    total.max_horizon_days.min(h)
                };
            }
            if let Some(e) = m.earliest_activity {
                total.earliest_activity = Some(total.earliest_activity.map_or(e, |cur| cur.min(e)));
            }
            macro_rules! add { ($($field:ident),*) => { $(total.$field = total.$field.saturating_add(m.$field);)* }; }
            add!(
                tokens_1m,
                previous_1m,
                tokens_1h,
                previous_1h,
                tokens_5h,
                previous_5h,
                tokens_24h,
                previous_24h,
                tokens_7d,
                priced_tokens_7d,
                turns_5h,
                sessions_5h
            );
            total.composition_5h.add(&m.composition_5h);
            total.velocity = sat_add_f64(total.velocity, m.velocity);
            total.tokens_per_second = sat_add_f64(total.tokens_per_second, m.tokens_per_second);
            total.estimated_api_5h = sat_add_f64(total.estimated_api_5h, m.estimated_api_5h);
            total.estimated_api_7d = sat_add_f64(total.estimated_api_7d, m.estimated_api_7d);
            total.cache_savings_5h = sat_add_f64(total.cache_savings_5h, m.cache_savings_5h);
            total.last_activity = total.last_activity.max(m.last_activity);
            for (to, from) in [
                (&mut total.minute_burn, &m.minute_burn),
                (&mut total.daily_burn, &m.daily_burn),
                (&mut total.hourly_burn_24h, &m.hourly_burn_24h),
                (&mut total.burn_15s_1h, &m.burn_15s_1h),
                (&mut total.minute_burn_24h, &m.minute_burn_24h),
                (&mut total.burn_15m_7d, &m.burn_15m_7d),
                (&mut total.burn_1h_30d, &m.burn_1h_30d),
                (&mut total.burn_6h_90d, &m.burn_6h_90d),
                (&mut total.daily_burn_365d, &m.daily_burn_365d),
            ] {
                if from.len() > to.len() {
                    let pad = from.len() - to.len();
                    to.splice(0..0, std::iter::repeat_n(0, pad));
                }
                let offset = to.len().saturating_sub(from.len());
                for (a, b) in to[offset..].iter_mut().zip(from) {
                    *a = a.saturating_add(*b);
                }
            }
            total.windows.combine_into(&m.windows);
            for model in &m.top_models {
                let entry = models
                    .entry(model.model.clone())
                    .or_insert_with(|| ModelUsage {
                        model: model.model.clone(),
                        ..Default::default()
                    });
                entry.tokens = entry.tokens.saturating_add(model.tokens);
                entry.turns = entry.turns.saturating_add(model.turns);
            }
        }
        total.top_models = models.into_values().collect();
        total
            .top_models
            .sort_by(|a, b| b.tokens.cmp(&a.tokens).then_with(|| a.model.cmp(&b.model)));
        total
    }
}

fn tail_padded(src: &[u64], len: usize) -> Vec<u64> {
    if src.len() >= len {
        src[src.len() - len..].to_vec()
    } else {
        let mut out = vec![0; len];
        let off = len - src.len();
        out[off..].copy_from_slice(src);
        out
    }
}

/// Moving-average window length (in buckets) for each timeframe when the user toggles
/// the Usage chart to Rolling Average mode.
pub fn rolling_avg_window(tf: Timeframe) -> usize {
    match tf {
        Timeframe::Hour1 => 20,   // 5m over 15s buckets
        Timeframe::Hours24 => 15, // 15m over 1m buckets
        Timeframe::Days7 => 12,   // 3h over 15m buckets
        Timeframe::Days30 => 24,  // 24h over 1h buckets
        Timeframe::Days90 => 12,  // 3d over 6h buckets
        Timeframe::Year1 => 7,    // 7d over 1d buckets
    }
}

/// Resolution-aware moving-average window length (adapts automatically for legacy/Crew fallback series).
pub fn rolling_avg_window_for_len(tf: Timeframe, len: usize) -> usize {
    match (tf, len) {
        (Timeframe::Hour1, 60) => 5,
        (Timeframe::Days7, 7) => 3,
        (Timeframe::Days30, 30) => 7,
        (Timeframe::Days90, 90) => 7,
        _ => rolling_avg_window(tf),
    }
}

/// Compute a trailing rolling moving average over `series`, keeping leading `unobs_prefix`
/// unobserved buckets at `0` so pre-history zeros never dilute early observed buckets.
pub fn rolling_average_series(series: &[u64], unobs_prefix: usize, window: usize) -> Vec<u64> {
    let w = window.max(1);
    let obs_start = unobs_prefix.min(series.len());
    let mut out = vec![0u64; series.len()];
    let mut running: u128 = 0;
    for i in obs_start..series.len() {
        running = running.saturating_add(u128::from(series[i]));
        if i >= obs_start + w {
            running = running.saturating_sub(u128::from(series[i - w]));
        }
        let count = (i - obs_start + 1).min(w) as u128;
        out[i] = (running / count).min(u128::from(u64::MAX)) as u64;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(at: i64, model: &str, input: u64, output: u64) -> Sample {
        Sample {
            at,
            model: model.into(),
            session: format!("s-{}", at / HOUR),
            tokens: Tokens {
                input,
                output,
                cache_read: 0,
                cache_write: 0,
                reasoning: 0,
            },
        }
    }

    #[test]
    fn multi_timeframe_aggregates_hot_samples_and_cold_rollups_honestly() {
        let now = 2_000_000_000_000_i64; // stable epoch ms
        let today = now.div_euclid(DAY);
        let hot = [
            sample(now - 5 * MINUTE, "claude-opus-4-6", 1_000, 500),
            sample(now - 3 * HOUR, "claude-opus-4-6", 2_000, 1_000),
            sample(now - 3 * DAY, "gpt-5", 4_000, 1_000),
        ];
        let mut r20 = DailyRollup::default();
        r20.fold_sample(&sample(now - 20 * DAY, "gpt-5", 10_000, 2_000), true);
        let mut r75 = DailyRollup::default();
        r75.fold_sample(
            &sample(now - 75 * DAY, "gemini-2.5-pro", 20_000, 5_000),
            true,
        );
        let mut r250 = DailyRollup::default();
        r250.fold_sample(&sample(now - 250 * DAY, "gpt-5", 50_000, 10_000), true);

        let rollups = vec![(today - 20, &r20), (today - 75, &r75), (today - 250, &r250)];
        let m = Metrics::from_samples_and_rollups(hot.iter(), rollups.into_iter(), now);

        assert_eq!(m.max_horizon_days, 365);
        assert_eq!(m.window(Timeframe::Hour1).tokens, 1_500);
        assert_eq!(m.window(Timeframe::Hours24).tokens, 4_500);
        assert_eq!(m.window(Timeframe::Days7).tokens, 9_500);
        assert_eq!(m.window(Timeframe::Days30).tokens, 9_500 + 12_000);
        assert_eq!(m.window(Timeframe::Days90).tokens, 9_500 + 12_000 + 25_000);
        assert_eq!(
            m.window(Timeframe::Year1).tokens,
            9_500 + 12_000 + 25_000 + 60_000
        );
        // Year1 never fabricates a prior-year delta.
        assert_eq!(m.window(Timeframe::Year1).previous_tokens, None);
        // Series lengths match high-resolution chart contracts across all 6 windows.
        assert_eq!(m.series(Timeframe::Hour1).len(), BUCKETS_1H);
        assert_eq!(m.series(Timeframe::Hours24).len(), BUCKETS_24H);
        assert_eq!(m.series(Timeframe::Days7).len(), BUCKETS_7D);
        assert_eq!(m.series(Timeframe::Days30).len(), BUCKETS_30D);
        assert_eq!(m.series(Timeframe::Days90).len(), BUCKETS_90D);
        assert_eq!(m.series(Timeframe::Year1).len(), BUCKETS_1Y);
        assert_eq!(
            m.series(Timeframe::Hour1).iter().sum::<u64>(),
            m.window(Timeframe::Hour1).tokens
        );
        assert_eq!(
            m.series(Timeframe::Days7).iter().sum::<u64>(),
            m.window(Timeframe::Days7).tokens
        );
        assert_eq!(
            m.series(Timeframe::Days30).iter().sum::<u64>(),
            m.window(Timeframe::Days30).tokens
        );
        assert_eq!(
            m.series(Timeframe::Days90).iter().sum::<u64>(),
            m.window(Timeframe::Days90).tokens
        );
        assert_eq!(
            m.series(Timeframe::Year1).iter().sum::<u64>(),
            m.window(Timeframe::Year1).tokens
        );
    }

    #[test]
    fn old_json_without_timeframe_fields_deserializes_cleanly() {
        let legacy = serde_json::json!({
            "tokens_1m": 10,
            "previous_1m": 0,
            "tokens_1h": 100,
            "previous_1h": 0,
            "tokens_5h": 100,
            "previous_5h": 0,
            "tokens_24h": 100,
            "previous_24h": 0,
            "tokens_7d": 100,
            "composition_5h": { "input": 50, "output": 50, "cache_read": 0, "cache_write": 0, "reasoning": 0 },
            "velocity": 1.0,
            "tokens_per_second": 0.1,
            "minute_burn": [],
            "daily_burn": [0, 0, 0, 0, 0, 0, 100],
            "estimated_api_5h": 0.1,
            "estimated_api_7d": 0.1,
            "cache_savings_5h": 0.0,
            "priced_tokens_7d": 100,
            "turns_5h": 1,
            "sessions_5h": 1,
            "last_activity": 123456,
            "top_models": []
        });
        let m: Metrics = serde_json::from_value(legacy).unwrap();
        assert_eq!(m.tokens_7d, 100);
        assert_eq!(m.series(Timeframe::Days7).len(), 7);
    }

    #[test]
    fn series_saturates_u64_max_and_ignores_extreme_i64_rollups() {
        let mut r = DailyRollup::default();
        r.fold_sample(&sample(1_000, "gpt-5", 100, 50), true);
        let m = Metrics::from_samples_and_rollups(
            std::iter::empty(),
            [(i64::MIN, &r), (i64::MAX, &r)].into_iter(),
            2_000_000_000_000,
        );
        assert_eq!(m.window(Timeframe::Year1).tokens, 0);

        let huge = Metrics {
            daily_burn_365d: vec![u64::MAX; MAX_HISTORY_DAYS],
            ..Default::default()
        };
        assert_eq!(huge.series(Timeframe::Days90), vec![u64::MAX; 90]);
        assert_eq!(huge.series(Timeframe::Year1), vec![u64::MAX; BUCKETS_1Y]);
    }

    #[test]
    fn nearest_nonempty_models_window_surfaces_13h_old_activity_from_1h() {
        let now = 1_800_000_000_000_i64;
        let samples = [
            sample(now - 13 * HOUR, "grok-4", 1_000, 250),
            sample(now - 13 * HOUR + 1_000, "grok-3-mini", 400, 100),
        ];
        let m = Metrics::from_samples(samples.iter(), now);
        assert!(m.window(Timeframe::Hour1).top_models.is_empty());
        assert_eq!(
            m.nearest_nonempty_models_window(Timeframe::Hour1),
            Some((Timeframe::Hours24, 2, 1_750))
        );
        assert_eq!(m.nearest_nonempty_models_window(Timeframe::Year1), None);

        let empty = Metrics::default();
        assert_eq!(empty.nearest_nonempty_models_window(Timeframe::Hour1), None);
    }

    #[test]
    fn fixed_clock_buckets_never_replot_completed_minutes_as_seconds_advance() {
        // Base minute boundary: 13:25:00.000
        let min_1325 = (1_800_000_000_000_i64 / MINUTE) * MINUTE;
        // Two turns inside the same fixed wall-clock minute 13:25 (at :05 and :55).
        let samples = [
            sample(min_1325 + 5_000, "gpt-6-astra", 1_000, 200),
            sample(min_1325 + 55_000, "gpt-6-astra", 2_000, 300),
        ];
        // Evaluate at 13:30:10 vs 13:30:50 (same wall-clock minute 13:30): bucket 54 must stay identical.
        let m_early = Metrics::from_samples(samples.iter(), min_1325 + 5 * MINUTE + 10_000);
        let m_late = Metrics::from_samples(samples.iter(), min_1325 + 5 * MINUTE + 50_000);
        assert_eq!(m_early.minute_burn[54], 3_500);
        assert_eq!(m_late.minute_burn[54], 3_500);
        assert_eq!(m_early.minute_burn, m_late.minute_burn);

        // At 13:31:05 (next minute), the exact immutable value shifts left by 1 slot to index 53.
        let m_next = Metrics::from_samples(samples.iter(), min_1325 + 6 * MINUTE + 5_000);
        assert_eq!(m_next.minute_burn[53], 3_500);
        assert_eq!(m_next.minute_burn[54], 0);
    }

    #[test]
    fn rolling_average_series_smooths_observed_buckets_without_bleeding_unobserved_zeros() {
        let raw = vec![0, 0, 100, 200, 300, 600, 0];
        let avg = rolling_average_series(&raw, 2, 3);
        assert_eq!(avg, vec![0, 0, 100, 150, 200, 366, 300]);
    }

    #[test]
    fn hours24_series_plots_1440_one_minute_increments_never_hourly_rollup_sums() {
        let now = (1_800_000_000_000_i64 / MINUTE) * MINUTE + 30_000;
        // 60 consecutive minutes each burning exactly 1,000,000 tokens (60M in one hour).
        let samples: Vec<Sample> = (0..60)
            .map(|k| sample(now - (k + 120) * MINUTE, "gpt-6-astra", 800_000, 200_000))
            .collect();
        let m = Metrics::from_samples(samples.iter(), now);
        let s24 = m.series(Timeframe::Hours24);
        assert_eq!(s24.len(), 1440);
        // Peak per-minute increment MUST be 1,000,000 (not 60,000,000 hourly rollup!).
        assert_eq!(s24.iter().copied().max(), Some(1_000_000));
        assert_eq!(s24.iter().copied().sum::<u64>(), 60_000_000);
        // Last 60 entries of minute_burn_24h must match minute_burn 1:1.
        assert_eq!(&s24[1380..], m.minute_burn.as_slice());
    }
}
