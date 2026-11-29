//! Normalized usage only: no prompts, answers, credentials or transcript bodies retained.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const MINUTE: i64 = 60_000;
pub const DAY: i64 = 86_400_000;

/// Sanitize floating-point rates and USD estimates at the shared analytics boundary.
pub fn finite_non_neg(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 { v } else { 0.0 }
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
}
impl Metrics {
    pub fn from_samples<'a>(samples: impl Iterator<Item = &'a Sample>, now: i64) -> Self {
        let mut m = Self {
            observed_at: now,
            minute_burn: vec![0; 60],
            daily_burn: vec![0; 7],
            ..Self::default()
        };
        let mut sessions = BTreeSet::new();
        let mut models: BTreeMap<String, ModelUsage> = BTreeMap::new();
        let mut recent = 0u64;
        let mut five = 0u64;
        let mut oldest_15 = now;
        let mut oldest_5 = now;
        for s in samples {
            if s.at > now.saturating_add(5_000) {
                continue;
            }
            let age = now.saturating_sub(s.at).max(0);
            if age >= 7 * DAY {
                continue;
            }
            let n = s.tokens.total();
            if n == 0 {
                continue;
            }
            m.tokens_7d = m.tokens_7d.saturating_add(n);
            let (cost, saved) = crate::valuation::compute_cost_and_cache_savings(
                &s.model,
                s.tokens.input,
                s.tokens.output,
                s.tokens.cache_read,
                s.tokens.cache_write,
            );
            m.estimated_api_7d += cost;
            if crate::valuation::model_rates_per_m(&s.model).is_some() {
                m.priced_tokens_7d = m.priced_tokens_7d.saturating_add(n);
            }
            if age < 300 * MINUTE {
                m.estimated_api_5h += cost;
                m.cache_savings_5h += saved;
            }
            let day = 6 - (age / DAY) as usize;
            m.daily_burn[day] = m.daily_burn[day].saturating_add(n);
            m.last_activity = Some(m.last_activity.unwrap_or(0).max(s.at));
            if age < MINUTE {
                m.tokens_1m = m.tokens_1m.saturating_add(n);
            } else if age < 2 * MINUTE {
                m.previous_1m = m.previous_1m.saturating_add(n);
            }
            if age < 60 * MINUTE {
                m.tokens_1h = m.tokens_1h.saturating_add(n);
                let i = 59 - (age / MINUTE) as usize;
                m.minute_burn[i] = m.minute_burn[i].saturating_add(n);
            } else if age < 120 * MINUTE {
                m.previous_1h = m.previous_1h.saturating_add(n);
            }
            if age < 300 * MINUTE {
                m.tokens_5h = m.tokens_5h.saturating_add(n);
                m.composition_5h.add(&s.tokens);
                m.turns_5h += 1;
                sessions.insert(&s.session);
                let model = models.entry(s.model.clone()).or_insert_with(|| ModelUsage {
                    model: s.model.clone(),
                    ..Default::default()
                });
                model.tokens = model.tokens.saturating_add(n);
                model.turns += 1;
            } else if age < 600 * MINUTE {
                m.previous_5h = m.previous_5h.saturating_add(n);
            }
            if age < DAY {
                m.tokens_24h = m.tokens_24h.saturating_add(n);
            } else if age < 2 * DAY {
                m.previous_24h = m.previous_24h.saturating_add(n);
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
        m.velocity = recent as f64 / ((now - oldest_15) as f64 / MINUTE as f64).clamp(1., 15.);
        m.tokens_per_second = if five > 0 {
            five as f64 / ((now - oldest_5) as f64 / 1000.).clamp(15., 300.)
        } else {
            0.
        };
        m.sessions_5h = sessions.len();
        m.top_models = models.into_values().collect();
        m.top_models.sort_by_key(|x| std::cmp::Reverse(x.tokens));

        m
    }
    pub fn cache_hit(&self) -> Option<f64> {
        let t = &self.composition_5h;
        let all = t
            .input
            .saturating_add(t.cache_read)
            .saturating_add(t.cache_write);
        (all > 0).then(|| 100. * t.cache_read as f64 / all as f64)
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
            let sat_add = |a: f64, b: f64| {
                let s = a + b;
                if s.is_finite() { s } else { f64::MAX }
            };
            total.velocity = sat_add(total.velocity, finite_non_neg(m.velocity));
            total.tokens_per_second =
                sat_add(total.tokens_per_second, finite_non_neg(m.tokens_per_second));
            total.estimated_api_5h =
                sat_add(total.estimated_api_5h, finite_non_neg(m.estimated_api_5h));
            total.estimated_api_7d =
                sat_add(total.estimated_api_7d, finite_non_neg(m.estimated_api_7d));
            total.cache_savings_5h =
                sat_add(total.cache_savings_5h, finite_non_neg(m.cache_savings_5h));
            total.last_activity = total.last_activity.max(m.last_activity);
            for (to, from) in [
                (&mut total.minute_burn, &m.minute_burn),
                (&mut total.daily_burn, &m.daily_burn),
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
