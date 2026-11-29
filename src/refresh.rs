//! User-owned polling cadence. Scheduling never changes observation freshness.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const PROVIDERS: [&str; 9] = [
    "claude",
    "codex",
    "antigravity",
    "gemini",
    "grok",
    "copilot",
    "opencode",
    "pi",
    "openrouter",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rate {
    pub usage_secs: u64,
    pub quota_secs: u64,
}
impl Rate {
    pub fn defaults(provider: &str) -> Self {
        Self {
            usage_secs: 5,
            quota_secs: if provider == "openrouter" { 60 } else { 45 },
        }
    }
    pub fn validate(self, provider: &str) -> Result<()> {
        ensure!(PROVIDERS.contains(&provider), "Unknown refresh provider.");
        ensure!(
            (1..=3600).contains(&self.usage_secs),
            "Local usage refresh must be 1–3,600 seconds."
        );
        let minimum = if provider == "openrouter" { 60 } else { 15 };
        ensure!(
            (minimum..=86_400).contains(&self.quota_secs),
            "Quota/API refresh must be {minimum}–86,400 seconds."
        );
        Ok(())
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Settings(pub BTreeMap<String, Rate>);
impl Settings {
    pub fn get(&self, provider: &str) -> Rate {
        self.0
            .get(provider)
            .copied()
            .unwrap_or_else(|| Rate::defaults(provider))
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.0.len() <= PROVIDERS.len(),
            "Too many provider refresh settings."
        );
        for (provider, rate) in &self.0 {
            rate.validate(provider)?;
        }
        Ok(())
    }
    pub fn tick_secs(&self) -> u64 {
        PROVIDERS
            .iter()
            .map(|p| self.get(p).usage_secs)
            .min()
            .unwrap_or(5)
            .min(5)
    }
}

/// Relative to the last attempt, including failures. Shortening/lengthening an
/// interval takes effect on the next tick without resetting every provider.
pub fn due(last: Option<i64>, seconds: u64, now: i64) -> bool {
    last.is_none_or(|last| {
        now < last || now.saturating_sub(last) as u64 >= seconds.saturating_mul(1000)
    })
}
