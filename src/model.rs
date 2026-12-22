use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum RoutingMode {
    Crew,
    Standalone,
}
impl std::fmt::Display for RoutingMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Crew => "Crew compatibility",
            Self::Standalone => "Trogdor standalone",
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum DesktopTheme {
    #[default]
    Graphite,
    Paper,
    Midnight,
    DreSynth,
    #[serde(alias = "purdurple")]
    #[value(alias = "purdurple")]
    Pedurple,
}
impl DesktopTheme {
    pub const ALL: [Self; 5] = [
        Self::Graphite,
        Self::Paper,
        Self::Midnight,
        Self::DreSynth,
        Self::Pedurple,
    ];
}
impl std::fmt::Display for DesktopTheme {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Graphite => "Graphite",
            Self::Paper => "Paper",
            Self::Midnight => "Midnight",
            Self::DreSynth => "Dre-Synth",
            Self::Pedurple => "Pedurple",
        })
    }
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TimeSeriesViz {
    #[default]
    Bars,
    Area,
    Lollipop,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelMixViz {
    #[default]
    Bars,
    Donut,
    Share,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccountDetailsViz {
    #[default]
    Bars,
    Gauges,
    Breakdown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UsageSeriesMode {
    /// Fixed wall-clock point-in-time bucket totals (default; immutable once closed).
    #[default]
    Actual,
    /// Rolling moving average across the selected time window.
    RollingAvg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChartPreferences {
    pub usage_burn: TimeSeriesViz,
    pub usage_series_mode: UsageSeriesMode,
    pub usage_models: ModelMixViz,
    pub account_usage: TimeSeriesViz,
    pub account_models: ModelMixViz,
    pub account_details: AccountDetailsViz,
    pub cloud_usage: TimeSeriesViz,
}

impl Default for ChartPreferences {
    fn default() -> Self {
        Self {
            usage_burn: TimeSeriesViz::Bars,
            usage_series_mode: UsageSeriesMode::Actual,
            usage_models: ModelMixViz::Donut,
            account_usage: TimeSeriesViz::Bars,
            account_models: ModelMixViz::Bars,
            account_details: AccountDetailsViz::Bars,
            cloud_usage: TimeSeriesViz::Bars,
        }
    }
}

impl ChartPreferences {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn validate(&self) -> Result<()> {
        Ok(())
    }
}

pub const MIN_STANDBY_QUOTA_SECS: u64 = 300;
pub const DEFAULT_STANDBY_QUOTA_SECS: u64 = 1_800;
pub const MAX_STANDBY_QUOTA_SECS: u64 = 86_400;
pub const STANDBY_QUOTA_PRESETS: &[(u64, &str)] = &[
    (300, "5m"),
    (900, "15m"),
    (1_800, "30m"),
    (3_600, "1h"),
    (21_600, "6h"),
    (86_400, "24h"),
];

pub fn validate_standby_quota_secs(secs: u64) -> Result<()> {
    ensure!(
        (MIN_STANDBY_QUOTA_SECS..=MAX_STANDBY_QUOTA_SECS).contains(&secs),
        "Standby quota interval must be between 5 minutes and 24 hours."
    );
    Ok(())
}

fn default_standby_quota_secs() -> u64 {
    DEFAULT_STANDBY_QUOTA_SECS
}

fn is_default_standby_quota_secs(secs: &u64) -> bool {
    *secs == DEFAULT_STANDBY_QUOTA_SECS
}

/// Default screen displayed when opening the system bar / tray dropdown.
/// `TokenBurn` is the standard default showing aggregate token burn and live account cards.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusBarView {
    #[default]
    TokenBurn,
    Resets,
    Maestro,
    Accounts,
}

impl StatusBarView {
    pub const ALL: [Self; 4] = [Self::TokenBurn, Self::Resets, Self::Maestro, Self::Accounts];

    pub fn label(self) -> &'static str {
        match self {
            Self::TokenBurn => "Token burn",
            Self::Resets => "Resets",
            Self::Maestro => "Maestro",
            Self::Accounts => "Accounts",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::TokenBurn => "Burn",
            Self::Resets => "Resets",
            Self::Maestro => "Maestro",
            Self::Accounts => "Accounts",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "burn" | "token_burn" | "token-burn" | "tokenburn" | "usage" => Some(Self::TokenBurn),
            "resets" | "reset" => Some(Self::Resets),
            "maestro" | "agents" => Some(Self::Maestro),
            "accounts" | "quota" | "quotas" => Some(Self::Accounts),
            _ => None,
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::TokenBurn
    }
}

impl std::fmt::Display for StatusBarView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Intensity of in-app milestone celebrations (token tiers, peak TPM records, and streaks).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CelebrationLevel {
    #[default]
    Full,
    Subtle,
    Off,
}

impl CelebrationLevel {
    pub const ALL: [Self; 3] = [Self::Full, Self::Subtle, Self::Off];

    pub fn label(self) -> &'static str {
        match self {
            Self::Full => "Full",
            Self::Subtle => "Subtle",
            Self::Off => "Off",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Full => {
                "Animated banners, hearth upgrades, and celebratory bursts on milestones."
            }
            Self::Subtle => "Quiet milestone badges and record updates without full-screen motion.",
            Self::Off => "No celebration overlays; personal records are still saved silently.",
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::Full
    }
}

impl std::fmt::Display for CelebrationLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

const MAX_MILESTONE_TPM: f64 = 1_000_000_000_000.0;
const MAX_MILESTONE_TOKEN_TIER: u64 = 1_000_000_000_000_000;
const MAX_MILESTONE_STREAK_TIER: u32 = 36_500;

pub const MAX_CELEBRATION_STATS: usize = 16;
pub const MAX_CELEBRATION_HISTORY: usize = 100;
const MAX_EVENT_SLUG_CHARS: usize = 32;
const MAX_EVENT_HEADLINE_CHARS: usize = 64;
const MAX_EVENT_BADGE_CHARS: usize = 36;
const MAX_EVENT_DETAIL_CHARS: usize = 140;

fn sanitize_record_text(raw: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_chars));
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek().copied() {
                // CSI sequence: ESC [ <params/intermediates> <final byte 0x40..=0x7E>
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                // OSC sequence: ESC ] ... BEL or ST (ESC \)
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\x07' {
                            break;
                        }
                        if next == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                // 2-byte ESC sequence
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        if c.is_control()
            || matches!(
                c,
                '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}'
            )
        {
            continue;
        }
        out.push(c);
        if out.chars().count() >= max_chars {
            break;
        }
    }
    out.trim().to_string()
}

/// Persisted all-time token burn high-water mark for a single horizon (minute/hour/day/week/month).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeakRecord {
    #[serde(default)]
    pub tokens: u64,
    #[serde(default)]
    pub recorded_at_ms: i64,
    #[serde(default)]
    pub active_accounts: u16,
    #[serde(default)]
    pub active_providers: u16,
    #[serde(default)]
    pub maestro_agents_running: u16,
    #[serde(default)]
    pub maestro_agents_total: u16,
}

impl PeakRecord {
    pub fn is_default(&self) -> bool {
        self.tokens == 0
            && self.recorded_at_ms == 0
            && self.active_accounts == 0
            && self.active_providers == 0
            && self.maestro_agents_running == 0
            && self.maestro_agents_total == 0
    }

    pub fn validate(&self, label: &str) -> Result<()> {
        ensure!(
            self.tokens <= MAX_MILESTONE_TOKEN_TIER,
            "{label} peak token record exceeds the maximum allowed value."
        );
        ensure!(
            self.recorded_at_ms >= 0,
            "{label} peak timestamp must be non-negative."
        );
        Ok(())
    }

    /// Update the high-water mark strictly when `tokens` beats the stored peak (capped to valid bounds).
    pub fn update_if_higher(
        &mut self,
        tokens: u64,
        recorded_at_ms: i64,
        active_accounts: u16,
        active_providers: u16,
        maestro_agents_running: u16,
        maestro_agents_total: u16,
    ) -> bool {
        let clamped = tokens.min(MAX_MILESTONE_TOKEN_TIER);
        if clamped == 0 || clamped <= self.tokens {
            return false;
        }
        self.tokens = clamped;
        self.recorded_at_ms = recorded_at_ms.max(0);
        self.active_accounts = active_accounts;
        self.active_providers = active_providers;
        self.maestro_agents_running = maestro_agents_running;
        self.maestro_agents_total = maestro_agents_total;
        true
    }
}

/// Lifetime summary statistics for a single celebration kind (keyed by celebration slug).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CelebrationStat {
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub first_hit_ms: i64,
    #[serde(default)]
    pub last_hit_ms: i64,
    #[serde(default)]
    pub peak_burn_tpm: f64,
    #[serde(default)]
    pub max_accounts: u16,
    #[serde(default)]
    pub max_maestro_running: u16,
}

impl CelebrationStat {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.first_hit_ms >= 0 && self.last_hit_ms >= 0,
            "Celebration hit timestamps must be non-negative."
        );
        ensure!(
            self.peak_burn_tpm.is_finite()
                && (0.0..=MAX_MILESTONE_TPM).contains(&self.peak_burn_tpm),
            "Celebration peak burn rate must be finite and within bounds."
        );
        Ok(())
    }
}

/// Snapshot of what was happening in Trogdor and Maestro at the exact moment a celebration fired.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CelebrationEventRecord {
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub headline: String,
    #[serde(default)]
    pub badge: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub triggered_at_ms: i64,
    #[serde(default)]
    pub live_burn_tpm: f64,
    #[serde(default)]
    pub cumulative_tokens: u64,
    #[serde(default)]
    pub accounts_monitored: u16,
    #[serde(default)]
    pub accounts_ready: u16,
    #[serde(default)]
    pub providers_active: u16,
    #[serde(default)]
    pub maestro_agents_total: u16,
    #[serde(default)]
    pub maestro_agents_running: u16,
    #[serde(default)]
    pub streak_days: u32,
}

impl CelebrationEventRecord {
    pub fn sanitized(mut self) -> Self {
        self.slug = sanitize_record_text(&self.slug, MAX_EVENT_SLUG_CHARS);
        self.headline = sanitize_record_text(&self.headline, MAX_EVENT_HEADLINE_CHARS);
        self.badge = sanitize_record_text(&self.badge, MAX_EVENT_BADGE_CHARS);
        self.detail = sanitize_record_text(&self.detail, MAX_EVENT_DETAIL_CHARS);
        self.triggered_at_ms = self.triggered_at_ms.max(0);
        self.live_burn_tpm = if self.live_burn_tpm.is_finite() {
            self.live_burn_tpm.clamp(0.0, MAX_MILESTONE_TPM)
        } else {
            0.0
        };
        self.cumulative_tokens = self.cumulative_tokens.min(MAX_MILESTONE_TOKEN_TIER);
        self.streak_days = self.streak_days.min(MAX_MILESTONE_STREAK_TIER);
        self
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.slug.is_empty() && self.slug.chars().count() <= MAX_EVENT_SLUG_CHARS,
            "Celebration event slug must be 1..=32 characters."
        );
        ensure!(
            self.headline.chars().count() <= MAX_EVENT_HEADLINE_CHARS
                && self.badge.chars().count() <= MAX_EVENT_BADGE_CHARS
                && self.detail.chars().count() <= MAX_EVENT_DETAIL_CHARS,
            "Celebration event text exceeds maximum allowed length."
        );
        ensure!(
            self.triggered_at_ms >= 0,
            "Celebration event timestamp must be non-negative."
        );
        ensure!(
            self.live_burn_tpm.is_finite()
                && (0.0..=MAX_MILESTONE_TPM).contains(&self.live_burn_tpm),
            "Celebration event burn rate must be finite and within bounds."
        );
        ensure!(
            self.cumulative_tokens <= MAX_MILESTONE_TOKEN_TIER,
            "Celebration event cumulative token count exceeds bounds."
        );
        ensure!(
            self.streak_days <= MAX_MILESTONE_STREAK_TIER,
            "Celebration event streak exceeds bounds."
        );
        Ok(())
    }
}

/// Persisted personal milestone records across sessions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MilestoneRecords {
    #[serde(default)]
    pub best_tpm: f64,
    #[serde(default)]
    pub highest_token_tier: u64,
    #[serde(default)]
    pub highest_streak_tier: u32,
    #[serde(default)]
    pub dragon_breath_hearth: bool,
    #[serde(default, skip_serializing_if = "PeakRecord::is_default")]
    pub peak_minute: PeakRecord,
    #[serde(default, skip_serializing_if = "PeakRecord::is_default")]
    pub peak_hour: PeakRecord,
    #[serde(default, skip_serializing_if = "PeakRecord::is_default")]
    pub peak_day: PeakRecord,
    #[serde(default, skip_serializing_if = "PeakRecord::is_default")]
    pub peak_week: PeakRecord,
    #[serde(default, skip_serializing_if = "PeakRecord::is_default")]
    pub peak_month: PeakRecord,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub best_streak_days: u32,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub total_celebrations_triggered: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub celebration_stats: BTreeMap<String, CelebrationStat>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub celebration_history: Vec<CelebrationEventRecord>,
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

impl Default for MilestoneRecords {
    fn default() -> Self {
        Self {
            best_tpm: 0.0,
            highest_token_tier: 0,
            highest_streak_tier: 0,
            dragon_breath_hearth: false,
            peak_minute: PeakRecord::default(),
            peak_hour: PeakRecord::default(),
            peak_day: PeakRecord::default(),
            peak_week: PeakRecord::default(),
            peak_month: PeakRecord::default(),
            best_streak_days: 0,
            total_celebrations_triggered: 0,
            celebration_stats: BTreeMap::new(),
            celebration_history: Vec::new(),
        }
    }
}

impl MilestoneRecords {
    pub fn is_default(&self) -> bool {
        self.best_tpm == 0.0
            && self.highest_token_tier == 0
            && self.highest_streak_tier == 0
            && !self.dragon_breath_hearth
            && self.peak_minute.is_default()
            && self.peak_hour.is_default()
            && self.peak_day.is_default()
            && self.peak_week.is_default()
            && self.peak_month.is_default()
            && self.best_streak_days == 0
            && self.total_celebrations_triggered == 0
            && self.celebration_stats.is_empty()
            && self.celebration_history.is_empty()
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.best_tpm.is_finite() && (0.0..=MAX_MILESTONE_TPM).contains(&self.best_tpm),
            "Best tokens/minute record must be finite and between 0 and 1,000,000,000,000."
        );
        ensure!(
            self.highest_token_tier <= MAX_MILESTONE_TOKEN_TIER,
            "Highest token tier record exceeds the maximum allowed value."
        );
        ensure!(
            self.highest_streak_tier <= MAX_MILESTONE_STREAK_TIER,
            "Highest streak tier record must be at most 36,500 days."
        );
        ensure!(
            self.best_streak_days <= MAX_MILESTONE_STREAK_TIER,
            "Best streak days record must be at most 36,500 days."
        );
        self.peak_minute.validate("Minute")?;
        self.peak_hour.validate("Hour")?;
        self.peak_day.validate("Day")?;
        self.peak_week.validate("Week")?;
        self.peak_month.validate("Month")?;
        ensure!(
            self.celebration_stats.len() <= MAX_CELEBRATION_STATS,
            "Celebration stats exceed the maximum allowed entry count."
        );
        for (slug, stat) in &self.celebration_stats {
            ensure!(
                !slug.is_empty() && slug.chars().count() <= MAX_EVENT_SLUG_CHARS,
                "Celebration stat key must be 1..=32 characters."
            );
            stat.validate()?;
        }
        ensure!(
            self.celebration_history.len() <= MAX_CELEBRATION_HISTORY,
            "Celebration history exceeds the maximum allowed entry count."
        );
        for event in &self.celebration_history {
            event.validate()?;
        }
        Ok(())
    }

    /// Record a live celebration hit in bounded lifetime stats and newest-first history.
    pub fn record_celebration_event(&mut self, event: CelebrationEventRecord) {
        let ev = event.sanitized();
        if ev.slug.is_empty() {
            return;
        }
        self.total_celebrations_triggered = self.total_celebrations_triggered.saturating_add(1);
        if self.celebration_stats.contains_key(&ev.slug)
            || self.celebration_stats.len() < MAX_CELEBRATION_STATS
        {
            let entry = self.celebration_stats.entry(ev.slug.clone()).or_default();
            entry.count = entry.count.saturating_add(1);
            if entry.first_hit_ms == 0
                || (ev.triggered_at_ms > 0 && ev.triggered_at_ms < entry.first_hit_ms)
            {
                entry.first_hit_ms = ev.triggered_at_ms;
            }
            if ev.triggered_at_ms >= entry.last_hit_ms {
                entry.last_hit_ms = ev.triggered_at_ms;
            }
            if ev.live_burn_tpm > entry.peak_burn_tpm {
                entry.peak_burn_tpm = ev.live_burn_tpm;
            }
            entry.max_accounts = entry.max_accounts.max(ev.accounts_monitored);
            entry.max_maestro_running = entry.max_maestro_running.max(ev.maestro_agents_running);
        }
        self.celebration_history.insert(0, ev);
        if self.celebration_history.len() > MAX_CELEBRATION_HISTORY {
            self.celebration_history.truncate(MAX_CELEBRATION_HISTORY);
        }
    }

    pub fn streak_hearth_tier(streak_days: u32, dragon_breath_hearth: bool) -> u8 {
        if dragon_breath_hearth || streak_days >= 100 {
            3
        } else if streak_days >= 30 {
            2
        } else if streak_days >= 7 {
            1
        } else {
            0
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopPreferences {
    pub theme: DesktopTheme,
    pub motion: bool,
    #[serde(default)]
    pub music: MusicPreferences,
    #[serde(default)]
    pub fire: FirePreferences,
    #[serde(default = "enabled")]
    pub menu_bar: bool,
    #[serde(default, skip_serializing_if = "StatusBarView::is_default")]
    pub status_bar_view: StatusBarView,
    #[serde(default = "enabled")]
    pub burnination_splash: bool,
    /// Saved launch-check preference. `--demo` and `--capture` do not rewrite
    /// this flag; [`Self::background_update_check`] keeps those launches off.
    #[serde(default = "enabled")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub update_channel: crate::updater::UpdateChannel,
    #[serde(default)]
    pub refresh: crate::refresh::Settings,
    #[serde(
        default = "default_standby_quota_secs",
        skip_serializing_if = "is_default_standby_quota_secs"
    )]
    pub standby_quota_secs: u64,
    /// Opt-in silent background keep-alive for short-lived 60m provider sessions (e.g. Antigravity).
    /// `--demo` and `--capture` keep this off via [`Self::background_session_refresh`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_refresh_sessions: bool,
    #[serde(default, skip_serializing_if = "ChartPreferences::is_default")]
    pub charts: ChartPreferences,
    #[serde(default, skip_serializing_if = "CelebrationLevel::is_default")]
    pub celebration_level: CelebrationLevel,
    #[serde(default, skip_serializing_if = "MilestoneRecords::is_default")]
    pub milestone_records: MilestoneRecords,
}
impl Default for DesktopPreferences {
    fn default() -> Self {
        Self {
            theme: DesktopTheme::default(),
            motion: true,
            music: MusicPreferences::default(),
            fire: FirePreferences::default(),
            menu_bar: true,
            status_bar_view: StatusBarView::default(),
            burnination_splash: true,
            auto_check_updates: true,
            update_channel: crate::updater::UpdateChannel::default(),
            refresh: Default::default(),
            standby_quota_secs: DEFAULT_STANDBY_QUOTA_SECS,
            auto_refresh_sessions: false,
            charts: ChartPreferences::default(),
            celebration_level: CelebrationLevel::default(),
            milestone_records: MilestoneRecords::default(),
        }
    }
}
fn enabled() -> bool {
    true
}

impl DesktopPreferences {
    pub fn validate(&self) -> Result<()> {
        self.fire.validate()?;
        self.refresh.validate()?;
        validate_standby_quota_secs(self.standby_quota_secs)?;
        self.charts.validate()?;
        self.milestone_records.validate()?;
        ensure!(
            self.music.volume <= 100,
            "Music volume must be between 0 and 100."
        );
        Ok(())
    }

    /// True only for a live launch. Demonstration and capture runs stay off
    /// even when the saved preference is true.
    pub fn background_update_check(&self, demo: bool, capture: bool) -> bool {
        self.auto_check_updates && !demo && !capture
    }

    /// True only for a live launch when the user opted into silent background session refresh.
    pub fn background_session_refresh(&self, demo: bool, capture: bool) -> bool {
        self.auto_refresh_sessions && !demo && !capture
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirePreferences {
    /// Observed tokens/minute at 25%, 50%, 75% and full intensity.
    pub thresholds: [u32; 4],
}
impl Default for FirePreferences {
    fn default() -> Self {
        Self {
            thresholds: [6250, 12500, 18750, 25000],
        }
    }
}
impl FirePreferences {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.thresholds[0] > 0
                && self.thresholds[3] <= 10_000_000
                && self.thresholds.windows(2).all(|p| p[0] < p[1]),
            "Fire thresholds must increase, from 1 to 10,000,000 tokens/minute."
        );
        Ok(())
    }
    pub fn intensity(&self, velocity: f64) -> f32 {
        if !velocity.is_finite() || velocity <= 0. {
            return 0.;
        }
        let mut previous = 0.;
        for (i, end) in self.thresholds.iter().enumerate() {
            let end = f64::from(*end);
            if velocity < end {
                return ((i as f64 + (velocity - previous) / (end - previous)) / 4.) as f32;
            }
            previous = end;
        }
        1.
    }
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MusicTrack {
    #[default]
    BurnishedGrove,
    DragonOfTheBuildForge,
}
impl MusicTrack {
    pub const ALL: [Self; 2] = [Self::BurnishedGrove, Self::DragonOfTheBuildForge];
}
impl std::fmt::Display for MusicTrack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::BurnishedGrove => "Burnished Grove",
            Self::DragonOfTheBuildForge => "Dragon of the Build Forge",
        })
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MusicPreferences {
    pub enabled: bool,
    pub track: MusicTrack,
    pub volume: u8,
}
impl Default for MusicPreferences {
    fn default() -> Self {
        Self {
            enabled: true,
            track: MusicTrack::default(),
            volume: 20,
        }
    }
}
use std::{collections::BTreeMap, fmt, str::FromStr};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, clap::ValueEnum,
)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Codex,
    Claude,
    Antigravity,
}
impl Provider {
    pub const ALL: [Self; 3] = [Self::Codex, Self::Claude, Self::Antigravity];
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Antigravity => "antigravity",
        }
    }
    pub fn config_env(self) -> &'static str {
        match self {
            Self::Codex => "CODEX_HOME",
            Self::Claude => "CLAUDE_CONFIG_DIR",
            Self::Antigravity => "HOME",
        }
    }
}
impl fmt::Display for Provider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
impl FromStr for Provider {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "codex" => Ok(Self::Codex),
            "claude" => Ok(Self::Claude),
            "antigravity" => Ok(Self::Antigravity),
            _ => bail!("Choose codex, claude or antigravity."),
        }
    }
}

/// Typed 4-provider routing & handoff scope covering all supported CLI harnesses
/// (Antigravity, Claude, Codex, and Grok) without breaking 3-variant managed `Provider`.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    clap::ValueEnum,
)]
#[serde(rename_all = "snake_case")]
pub enum RoutingProvider {
    Antigravity,
    Claude,
    Codex,
    Grok,
}

impl RoutingProvider {
    pub const ALL: [Self; 4] = [Self::Antigravity, Self::Claude, Self::Codex, Self::Grok];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Grok => "grok",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Antigravity => "Antigravity",
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Grok => "Grok",
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            Self::Antigravity => "AGY",
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Grok => "Grok",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "antigravity" | "agy" => Some(Self::Antigravity),
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "grok" => Some(Self::Grok),
            _ => None,
        }
    }
}

impl fmt::Display for RoutingProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

impl FromStr for RoutingProvider {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s).ok_or_else(|| anyhow::anyhow!("Choose antigravity, claude, codex or grok."))
    }
}

impl From<Provider> for RoutingProvider {
    fn from(p: Provider) -> Self {
        match p {
            Provider::Codex => Self::Codex,
            Provider::Claude => Self::Claude,
            Provider::Antigravity => Self::Antigravity,
        }
    }
}

impl TryFrom<RoutingProvider> for Provider {
    type Error = ();
    fn try_from(p: RoutingProvider) -> std::result::Result<Self, Self::Error> {
        match p {
            RoutingProvider::Codex => Ok(Self::Codex),
            RoutingProvider::Claude => Ok(Self::Claude),
            RoutingProvider::Antigravity => Ok(Self::Antigravity),
            RoutingProvider::Grok => Err(()),
        }
    }
}

impl From<crate::harvest::Harness> for RoutingProvider {
    fn from(h: crate::harvest::Harness) -> Self {
        match h {
            crate::harvest::Harness::Antigravity => Self::Antigravity,
            crate::harvest::Harness::Claude => Self::Claude,
            crate::harvest::Harness::Codex => Self::Codex,
            crate::harvest::Harness::Grok => Self::Grok,
        }
    }
}

impl From<RoutingProvider> for crate::harvest::Harness {
    fn from(p: RoutingProvider) -> Self {
        match p {
            RoutingProvider::Antigravity => Self::Antigravity,
            RoutingProvider::Claude => Self::Claude,
            RoutingProvider::Codex => Self::Codex,
            RoutingProvider::Grok => Self::Grok,
        }
    }
}

/// How many accounts of a provider stage must be exhausted before handing off to the next provider.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", content = "count", rename_all = "snake_case")]
pub enum ExhaustionRule {
    #[default]
    AllAccounts,
    MaxAccounts(u8),
}

impl ExhaustionRule {
    pub fn short_label(self) -> String {
        match self {
            Self::AllAccounts => "all".into(),
            Self::MaxAccounts(n) => format!("{n}"),
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::AllAccounts => "All accounts".into(),
            Self::MaxAccounts(1) => "1 account".into(),
            Self::MaxAccounts(n) => format!("{n} accounts"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderStage {
    pub provider: RoutingProvider,
    #[serde(default)]
    pub exhaustion: ExhaustionRule,
}

fn default_true() -> bool {
    true
}

/// Terminal fallback when every CLI account in a provider or multi-provider chain is exhausted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExhaustionFallback {
    #[default]
    None,
    Ollama {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    OpenRouter {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
}

impl ExhaustionFallback {
    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::None => "Stop & alert",
            Self::Ollama { .. } => "Local Ollama ($0)",
            Self::OpenRouter { .. } => "OpenRouter (Cloud API)",
        }
    }

    pub fn short_label(&self) -> &'static str {
        match self {
            Self::None => "Stop",
            Self::Ollama { .. } => "Ollama",
            Self::OpenRouter { .. } => "OpenRouter",
        }
    }

    pub fn validate(&self) -> Result<()> {
        match self {
            Self::None => Ok(()),
            Self::Ollama { model: Some(m) } => {
                ensure!(
                    crate::ollama::validate_model_id(m),
                    "Ollama fallback model identifier is invalid."
                );
                Ok(())
            }
            Self::OpenRouter { model: Some(m) } => {
                ensure!(
                    !m.trim().is_empty() && m.len() <= 128 && !m.chars().any(char::is_control),
                    "Fallback model identifier must be 1–128 printable characters."
                );
                Ok(())
            }
            Self::Ollama { model: None } | Self::OpenRouter { model: None } => Ok(()),
        }
    }
}

/// How Trogdor packages session memory when handing off work to another account or tool.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffContextMode {
    /// Hybrid smart summary: AI-condensed brief (with instant deterministic fallback) paired
    /// with verbatim Git state, project rules, touched files, and latest turns.
    #[default]
    SmartSummary,
    /// Full verbatim turns plus selected workspace layers (instant, zero extra tokens).
    FullContext,
}

impl HandoffContextMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::SmartSummary => "Smart summary",
            Self::FullContext => "Full context",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::SmartSummary => {
                "Condensed brief + exact git state, rules & latest messages. Smallest and cleanest for the next agent."
            }
            Self::FullContext => {
                "Full verbatim recent turns + workspace state. Instant, zero extra tokens, nothing paraphrased."
            }
        }
    }
}

/// Summarizer cascade used when `HandoffContextMode::SmartSummary` is active.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffSummarizer {
    /// Auto cascade: current harness (if spare quota) → local Ollama → destination harness → instant local.
    #[default]
    Auto,
    /// Local Ollama only ($0, private, zero cloud quota; falls back to instant local if offline).
    LocalOllama,
    /// Instant deterministic local compaction only (0 tokens, 0 wait).
    InstantLocal,
}

impl HandoffSummarizer {
    pub const ALL: [Self; 3] = [Self::Auto, Self::LocalOllama, Self::InstantLocal];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (Smart cascade)",
            Self::LocalOllama => "Local Ollama ($0)",
            Self::InstantLocal => "Instant local (0 wait)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Auto => "Auto AI",
            Self::LocalOllama => "Ollama AI",
            Self::InstantLocal => "Instant",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Auto => {
                "Uses tool-disabled Claude (if spare quota), then local Ollama ($0), then instant local fallback."
            }
            Self::LocalOllama => {
                "Summarizes locally with Ollama ($0, private, zero cloud quota); falls back to instant local if offline."
            }
            Self::InstantLocal => {
                "Deterministic local compaction only — zero AI calls, zero tokens, zero wait."
            }
        }
    }
}

impl std::fmt::Display for HandoffSummarizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Primary handoff delivery CTA promoted on the Continue screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffDeliveryMode {
    #[default]
    Terminal,
    ClipboardOnly,
}

impl HandoffDeliveryMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Terminal => "Open in Terminal",
            Self::ClipboardOnly => "Copy for Desktop app",
        }
    }
}

/// Persisted handoff defaults & context-packaging rules inside `Policy`.
/// Core security invariants (secret redaction, Tier-0 nonce fencing, fresh-quota gating,
/// explicit user launch confirmation, and no auto-replay) are always-on and non-configurable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HandoffPolicy {
    pub context_mode: HandoffContextMode,
    pub summarizer: HandoffSummarizer,
    pub include_git_state: bool,
    pub include_project_docs: bool,
    pub include_checkpoint: bool,
    pub include_artifacts: bool,
    pub include_tool_trail: bool,
    pub max_turns: u16,
    pub delivery: HandoffDeliveryMode,
    pub update_system_default: bool,
    pub expand_preview: bool,
    pub show_limit_banner: bool,
    #[serde(default, skip_serializing_if = "ExhaustionFallback::is_none")]
    pub fallback: ExhaustionFallback,
}

impl Default for HandoffPolicy {
    fn default() -> Self {
        Self {
            context_mode: HandoffContextMode::SmartSummary,
            summarizer: HandoffSummarizer::Auto,
            include_git_state: true,
            include_project_docs: true,
            include_checkpoint: true,
            include_artifacts: true,
            include_tool_trail: true,
            max_turns: 64,
            delivery: HandoffDeliveryMode::Terminal,
            update_system_default: false,
            expand_preview: false,
            show_limit_banner: true,
            fallback: ExhaustionFallback::None,
        }
    }
}

impl HandoffPolicy {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn summary_chip(&self) -> String {
        let mode = match self.context_mode {
            HandoffContextMode::SmartSummary => {
                format!("Smart · {}", self.summarizer.short_label())
            }
            HandoffContextMode::FullContext => "Full".into(),
        };
        let mut layers = Vec::new();
        if self.include_git_state {
            layers.push("Git");
        }
        if self.include_project_docs {
            layers.push("Rules");
        }
        if layers.is_empty() {
            format!("{mode} · {}t", self.max_turns)
        } else {
            format!("{mode} · {}t · {}", self.max_turns, layers.join("+"))
        }
    }
}

/// Reusable multi-provider handoff chain (2..=4 unique providers in any user-chosen order).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MultiProviderPolicy {
    pub id: String,
    pub name: String,
    pub stages: Vec<ProviderStage>,
    #[serde(default = "default_true")]
    pub require_confirmation: bool,
    #[serde(default, skip_serializing_if = "ExhaustionFallback::is_none")]
    pub fallback: ExhaustionFallback,
}

impl MultiProviderPolicy {
    pub fn flow_summary(&self) -> String {
        let base = self
            .stages
            .iter()
            .map(|s| {
                format!(
                    "{} ({})",
                    s.provider.short_name(),
                    s.exhaustion.short_label()
                )
            })
            .collect::<Vec<_>>()
            .join(" → ");
        if self.fallback.is_none() {
            base
        } else {
            format!("{base} → {}", self.fallback.short_label())
        }
    }
}

/// Whether a provider stays within its own accounts or hands off across a multi-provider chain.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum HandoffScope {
    #[default]
    SingleProviderOnly,
    MultiProvider {
        policy_id: String,
    },
}

fn default_provider_threshold() -> f64 {
    90.0
}

fn default_provider_strategy() -> Strategy {
    Strategy::FillThenSwitch
}

/// Per-provider account rotation order, fallback strategy, switch threshold, and handoff scope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderRotationPolicy {
    #[serde(default)]
    pub account_order: Vec<String>,
    #[serde(default = "default_provider_strategy")]
    pub strategy: Strategy,
    #[serde(default = "default_provider_threshold")]
    pub threshold_pct: f64,
    #[serde(default)]
    pub handoff: HandoffScope,
}

impl Default for ProviderRotationPolicy {
    fn default() -> Self {
        Self {
            account_order: Vec::new(),
            strategy: Strategy::FillThenSwitch,
            threshold_pct: 90.0,
            handoff: HandoffScope::SingleProviderOnly,
        }
    }
}

impl ProviderRotationPolicy {
    /// Rank a full inventory account key (`crew:<provider>:<id>` or `private:<provider>:<id>`)
    /// against `account_order` (matching exact full keys or bare account IDs).
    pub fn rank_full_key(&self, account_key: &str) -> Option<usize> {
        let bare = account_key.rsplit(':').next().unwrap_or(account_key);
        self.account_order
            .iter()
            .position(|entry| entry == account_key || entry == bare)
    }

    /// Rank a standalone private account (`Store::select_inner`) against `account_order`.
    pub fn rank_standalone(&self, provider: Provider, account_id: &str) -> Option<usize> {
        let full = format!("private:{}:{account_id}", provider.as_str());
        self.account_order
            .iter()
            .position(|entry| entry == &full || entry == account_id)
    }
}

fn valid_account_order_entry(provider: RoutingProvider, entry: &str) -> bool {
    if entry.is_empty() || entry.len() > 128 || entry.chars().any(char::is_control) {
        return false;
    }
    if let Some((prefix, rest)) = entry.split_once(':') {
        if !matches!(prefix, "crew" | "private") {
            return false;
        }
        let Some((prov, id)) = rest.split_once(':') else {
            return false;
        };
        prov == provider.as_str()
            && !id.is_empty()
            && id.len() <= 64
            && id.as_bytes()[0].is_ascii_alphanumeric()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    } else {
        validate_id(entry).is_ok()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Strategy {
    LeastUsed,
    FillThenSwitch,
    RoundRobin,
}
impl fmt::Display for Strategy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::LeastUsed => "Least used",
            Self::FillThenSwitch => "Fill then switch",
            Self::RoundRobin => "Round robin",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkType {
    General,
    Coding,
    DeepReasoning,
    FastTriage,
    LocalPrivate,
    LongContext,
}
impl WorkType {
    pub const ALL: [Self; 6] = [
        Self::General,
        Self::Coding,
        Self::DeepReasoning,
        Self::FastTriage,
        Self::LocalPrivate,
        Self::LongContext,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Coding => "Code",
            Self::DeepReasoning => "Reasoning",
            Self::FastTriage => "Fast",
            Self::LocalPrivate => "Local",
            Self::LongContext => "Long ctx",
        }
    }
}

/// Extensible routing-policy slot reserved for upcoming Crew work-type intelligence.
/// Inert in active selection until explicitly activated; serialized only when non-empty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkTypeRule {
    pub work_type: WorkType,
    #[serde(default)]
    pub preferred_targets: Vec<String>,
    #[serde(default)]
    pub min_context_tokens: Option<u64>,
    #[serde(default)]
    pub prefer_local: bool,
    #[serde(default)]
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Policy {
    /// Approved provider order for managed turns; empty keeps the requested provider.
    #[serde(default)]
    pub provider_order: Vec<Provider>,
    #[serde(default)]
    pub excluded_providers: Vec<Provider>,
    #[serde(default)]
    pub clients: BTreeMap<ClientKind, BTreeMap<Provider, ClientRule>>,
    pub threshold_pct: f64,
    pub window_thresholds: BTreeMap<String, f64>,
    pub stale_after_secs: u64,
    pub strategy: Strategy,
    pub paused: bool,
    /// Reserved for future Crew work-type routing rules (zero SQLite DDL changes required).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub work_type_rules: Vec<WorkTypeRule>,
    /// Per-provider account rotation order, threshold, fallback strategy, and handoff scope.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub provider_policies: BTreeMap<RoutingProvider, ProviderRotationPolicy>,
    /// Named multi-provider handoff chains reusable across any configured provider tool.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub multi_provider_policies: Vec<MultiProviderPolicy>,
    /// Context-packaging, hybrid smart summarization, delivery, and fallback defaults for handoffs.
    #[serde(default, skip_serializing_if = "HandoffPolicy::is_default")]
    pub handoff: HandoffPolicy,
    /// Opt-in Reset Predictor routing: prioritize burning low-utilization accounts that have fresh,
    /// confirmed remaining quota before an imminent personal or predicted provider reset.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reset_predictor_harvest: bool,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            provider_order: vec![],
            excluded_providers: vec![],
            clients: BTreeMap::new(),
            threshold_pct: 90.0,
            window_thresholds: BTreeMap::new(),
            stale_after_secs: 180,
            strategy: Strategy::FillThenSwitch,
            paused: false,
            work_type_rules: vec![],
            provider_policies: BTreeMap::new(),
            multi_provider_policies: Vec::new(),
            handoff: HandoffPolicy::default(),
            reset_predictor_harvest: false,
        }
    }
}
impl Policy {
    pub fn permits(&self, provider: Provider) -> bool {
        !self.excluded_providers.contains(&provider)
            && (self.provider_order.is_empty() || self.provider_order.contains(&provider))
    }
    pub fn is_globally_excluded(&self, provider: RoutingProvider) -> bool {
        Provider::try_from(provider)
            .ok()
            .is_some_and(|p| self.excluded_providers.contains(&p))
    }
    pub fn provider_policy(&self, provider: RoutingProvider) -> ProviderRotationPolicy {
        self.provider_policies
            .get(&provider)
            .cloned()
            .unwrap_or_else(|| ProviderRotationPolicy {
                account_order: Vec::new(),
                strategy: self.strategy,
                threshold_pct: self.threshold_pct,
                handoff: HandoffScope::SingleProviderOnly,
            })
    }
    pub fn effective_provider_threshold(&self, provider: RoutingProvider) -> f64 {
        self.provider_policies
            .get(&provider)
            .map_or(self.threshold_pct, |p| p.threshold_pct)
    }
    pub fn effective_threshold(&self, provider: RoutingProvider, window_key: &str) -> f64 {
        self.window_thresholds
            .get(window_key)
            .copied()
            .unwrap_or_else(|| self.effective_provider_threshold(provider))
    }
    pub fn effective_strategy(&self, provider: RoutingProvider) -> Strategy {
        self.provider_policies
            .get(&provider)
            .map_or(self.strategy, |p| p.strategy)
    }
    pub fn multi_provider_policy(&self, id: &str) -> Option<&MultiProviderPolicy> {
        self.multi_provider_policies.iter().find(|p| p.id == id)
    }
    /// Atomically remove a multi-provider chain and reset any providers bound to it back to
    /// `SingleProviderOnly` so validation invariants are always preserved.
    pub fn delete_multi_provider_policy(&mut self, id: &str) -> bool {
        let before = self.multi_provider_policies.len();
        self.multi_provider_policies.retain(|p| p.id != id);
        let removed = self.multi_provider_policies.len() != before;
        if removed {
            for cfg in self.provider_policies.values_mut() {
                if matches!(&cfg.handoff, HandoffScope::MultiProvider { policy_id } if policy_id == id)
                {
                    cfg.handoff = HandoffScope::SingleProviderOnly;
                }
            }
        }
        removed
    }
    pub fn client_rule(&self, client: ClientKind, source: Provider) -> ClientRule {
        self.clients
            .get(&client)
            .and_then(|rules| rules.get(&source))
            .cloned()
            .unwrap_or_else(|| ClientRule {
                targets: if client == ClientKind::Trogdor && !self.provider_order.is_empty() {
                    std::iter::once(source)
                        .chain(self.provider_order.iter().copied().filter(|p| *p != source))
                        .collect()
                } else {
                    vec![source]
                },
                confirm: client != ClientKind::Trogdor,
            })
    }
    pub fn validate(&self) -> Result<()> {
        let unique = |items: &[Provider]| {
            items.len() <= Provider::ALL.len()
                && items
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    == items.len()
        };
        ensure!(
            unique(&self.excluded_providers),
            "Choose each excluded provider once."
        );
        ensure!(
            self.clients.len() <= ClientKind::ALL.len(),
            "Too many client policies."
        );
        for rules in self.clients.values() {
            ensure!(
                rules.len() <= Provider::ALL.len(),
                "Too many source providers."
            );
            for rule in rules.values() {
                ensure!(unique(&rule.targets), "Choose each destination once.");
            }
        }
        ensure!(
            self.provider_order.len() <= Provider::ALL.len()
                && self
                    .provider_order
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    == self.provider_order.len(),
            "Choose each supported provider at most once."
        );
        ensure!(
            valid_pct(self.threshold_pct) && self.threshold_pct >= 1.0,
            "Switch threshold must be between 1 and 100 percent."
        );
        ensure!(
            (60..=3600).contains(&self.stale_after_secs),
            "Freshness must be between 60 and 3600 seconds."
        );
        ensure!(
            self.window_thresholds.len() <= 16,
            "At most 16 window limits are supported."
        );
        for (key, pct) in &self.window_thresholds {
            validate_id(key)?;
            ensure!(
                valid_pct(*pct) && *pct >= 1.0,
                "Window limits must be between 1 and 100 percent."
            );
        }
        ensure!(
            self.work_type_rules.len() <= 16,
            "At most 16 work-type routing rules are supported."
        );
        let mut seen_work = std::collections::BTreeSet::new();
        for rule in &self.work_type_rules {
            ensure!(
                seen_work.insert(rule.work_type),
                "Each work type may appear at most once."
            );
            ensure!(
                rule.preferred_targets.len() <= 8,
                "At most 8 targets per work-type rule."
            );
            ensure!(
                rule.min_context_tokens
                    .is_none_or(|n| (512..=4_194_304).contains(&n)),
                "Work-type minimum context must be between 512 and 4,194,304 tokens."
            );
            let mut seen_targets = std::collections::BTreeSet::new();
            for t in &rule.preferred_targets {
                ensure!(
                    !t.trim().is_empty()
                        && t.len() <= 128
                        && !t.chars().any(char::is_control)
                        && seen_targets.insert(t.as_str()),
                    "Invalid or duplicate work-type target identifier."
                );
            }
        }
        ensure!(
            self.multi_provider_policies.len() <= 16,
            "At most 16 multi-provider handoff chains are supported."
        );
        let mut seen_chain_ids = std::collections::BTreeSet::new();
        for chain in &self.multi_provider_policies {
            validate_id(&chain.id)?;
            ensure!(
                seen_chain_ids.insert(chain.id.as_str()),
                "Each multi-provider handoff chain must have a unique ID."
            );
            let trimmed_name = chain.name.trim();
            ensure!(
                !trimmed_name.is_empty()
                    && chain.name.chars().count() <= 48
                    && chain.name.len() <= 192
                    && !chain.name.chars().any(char::is_control),
                "Handoff chain names must be 1–48 printable characters."
            );
            ensure!(
                (2..=RoutingProvider::ALL.len()).contains(&chain.stages.len()),
                "A multi-provider handoff chain must contain 2 to 4 unique providers."
            );
            let mut seen_stage_providers = std::collections::BTreeSet::new();
            for stage in &chain.stages {
                ensure!(
                    seen_stage_providers.insert(stage.provider),
                    "Choose each provider at most once in a handoff chain."
                );
                if let ExhaustionRule::MaxAccounts(count) = stage.exhaustion {
                    ensure!(
                        (1..=20).contains(&count),
                        "Accounts to exhaust before handoff must be between 1 and 20."
                    );
                }
            }
            chain.fallback.validate()?;
        }
        ensure!(
            (1..=64).contains(&self.handoff.max_turns),
            "Handoff recent messages limit must be between 1 and 64."
        );
        self.handoff.fallback.validate()?;
        ensure!(
            self.provider_policies.len() <= RoutingProvider::ALL.len(),
            "Too many provider policies."
        );
        for (&provider, cfg) in &self.provider_policies {
            ensure!(
                valid_pct(cfg.threshold_pct) && cfg.threshold_pct >= 1.0,
                "Provider switch threshold must be between 1 and 100 percent."
            );
            ensure!(
                cfg.account_order.len() <= 20,
                "At most 20 accounts can be ordered per provider."
            );
            let mut seen_accts = std::collections::BTreeSet::new();
            for acct in &cfg.account_order {
                ensure!(
                    valid_account_order_entry(provider, acct) && seen_accts.insert(acct.as_str()),
                    "Invalid or duplicate account in provider rotation order."
                );
            }
            if let HandoffScope::MultiProvider { policy_id } = &cfg.handoff {
                validate_id(policy_id)?;
                ensure!(
                    seen_chain_ids.contains(policy_id.as_str()),
                    "Selected multi-provider handoff chain does not exist."
                );
            }
        }
        Ok(())
    }
    pub fn threshold(&self, key: &str) -> f64 {
        self.window_thresholds
            .get(key)
            .copied()
            .unwrap_or(self.threshold_pct)
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    clap::ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
pub enum ClientKind {
    #[default]
    Trogdor,
    Maestro,
    NativeCli,
    NativeDesktop,
}
impl ClientKind {
    pub const ALL: [Self; 4] = [
        Self::Trogdor,
        Self::Maestro,
        Self::NativeCli,
        Self::NativeDesktop,
    ];
}
impl fmt::Display for ClientKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Trogdor => "Trogdor",
            Self::Maestro => "Maestro",
            Self::NativeCli => "Native CLI",
            Self::NativeDesktop => "Native desktop",
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientRule {
    pub targets: Vec<Provider>,
    pub confirm: bool,
}
fn valid_pct(p: f64) -> bool {
    p.is_finite() && (0.0..=100.0).contains(&p)
}
pub fn validate_id(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= 48
            && id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'),
        "Account names use 1–48 lowercase letters, digits, or hyphens."
    );
    ensure!(
        !id.starts_with('-'),
        "Account names must start with a letter or digit."
    );
    let upper = id.to_ascii_uppercase();
    ensure!(
        ![
            "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
            "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9"
        ]
        .contains(&upper.as_str()),
        "That account name is reserved by Windows."
    );
    Ok(())
}

/// Normalize a user-entered account name into a canonical lowercase profile ID
/// (`1–48` ASCII lowercase letters, digits, or hyphens) safe on case-insensitive
/// filesystems (macOS APFS / Windows NTFS).
///
/// Accepts uppercase letters (`TokenBurner000` -> `tokenburner000`), underscores,
/// and spaces (`My_Account 1` -> `my-account-1`) while strictly rejecting path
/// separators, dots, control characters, leading hyphens, and Windows reserved names.
pub fn normalize_account_id(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    ensure!(
        !trimmed.is_empty(),
        "Enter an account name (1–48 letters, numbers, hyphens, underscores, or spaces)."
    );
    ensure!(
        trimmed
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b' ')),
        "Account names use letters, numbers, hyphens, underscores, or spaces (1–48 characters)."
    );
    ensure!(
        !trimmed.starts_with(['-', '_']),
        "Account names must start with a letter or number."
    );
    let mut out = String::with_capacity(trimmed.len());
    let mut prev_hyphen = false;
    for b in trimmed.bytes() {
        let ch = match b {
            b'A'..=b'Z' => (b + 32) as char,
            b'_' | b' ' => '-',
            _ => b as char,
        };
        if ch == '-' {
            if !prev_hyphen {
                out.push('-');
                prev_hyphen = true;
            }
        } else {
            out.push(ch);
            prev_hyphen = false;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    ensure!(
        out.len() <= 48,
        "Account names must be 48 characters or fewer."
    );
    validate_id(&out)?;
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub provider: Provider,
    pub enabled: bool,
    pub daily_token_limit: Option<u64>,
    pub authenticated: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaWindow {
    pub key: String,
    pub label: String,
    pub used_pct: f64,
    pub resets_at_ms: Option<i64>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Observation {
    pub observed_at_ms: i64,
    pub source: String,
    pub windows: Vec<QuotaWindow>,
    pub tokens_24h: u64,
    pub tokens_per_minute: f64,
    pub usage_complete: bool,
    #[serde(default)]
    pub quota_complete: bool,
    pub note: Option<String>,
}
impl Observation {
    pub fn unknown(now: i64, note: &str) -> Self {
        Self {
            observed_at_ms: now,
            source: "unavailable".into(),
            windows: vec![],
            tokens_24h: 0,
            tokens_per_minute: 0.0,
            usage_complete: false,
            quota_complete: false,
            note: Some(note.into()),
        }
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.observed_at_ms > 0 && self.windows.len() <= 16,
            "Invalid quota observation."
        );
        ensure!(
            self.tokens_per_minute.is_finite() && self.tokens_per_minute >= 0.0,
            "Invalid burn rate."
        );
        let mut seen = std::collections::BTreeSet::new();
        for w in &self.windows {
            validate_id(&w.key)?;
            ensure!(
                seen.insert(&w.key) && valid_pct(w.used_pct),
                "Invalid or duplicated quota window."
            );
            ensure!(
                w.label.len() <= 80 && !w.label.chars().any(char::is_control),
                "Invalid quota label."
            );
            ensure!(
                w.resets_at_ms.is_none_or(|r| r > 0),
                "Invalid quota reset time."
            );
        }
        ensure!(
            self.source.len() <= 64 && self.note.as_ref().is_none_or(|s| s.len() <= 256),
            "Observation text exceeds the limit."
        );
        Ok(())
    }
    pub fn pressure(&self) -> f64 {
        self.windows.iter().map(|w| w.used_pct).fold(0.0, f64::max)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Readiness {
    Ready,
    Limited,
    Unknown,
    Stale,
    Disabled,
}
impl fmt::Display for Readiness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Ready => "Ready",
            Self::Limited => "At your limit",
            Self::Unknown => "Quota unknown",
            Self::Stale => "Needs refresh",
            Self::Disabled => "Paused",
        })
    }
}
pub fn readiness(
    account: &Account,
    observation: Option<&Observation>,
    policy: &Policy,
    now: i64,
) -> Readiness {
    if !account.enabled {
        return Readiness::Disabled;
    }
    let Some(o) = observation else {
        return Readiness::Unknown;
    };
    if o.validate().is_err() {
        return Readiness::Unknown;
    }
    // A manual launch cannot bypass a last-known limit merely because it aged out.
    let provider = RoutingProvider::from(account.provider);
    if o.windows
        .iter()
        .any(|w| w.used_pct >= policy.effective_threshold(provider, &w.key))
    {
        return Readiness::Limited;
    }
    if o.observed_at_ms > now + 5000
        || now.saturating_sub(o.observed_at_ms) > policy.stale_after_secs as i64 * 1000
    {
        return Readiness::Stale;
    }
    if o.windows.is_empty() || !o.quota_complete {
        return Readiness::Unknown;
    }
    if o.windows
        .iter()
        .any(|w| w.resets_at_ms.is_some_and(|r| r <= now))
    {
        return Readiness::Stale;
    }
    if o.windows
        .iter()
        .any(|w| w.used_pct >= policy.effective_threshold(provider, &w.key))
    {
        Readiness::Limited
    } else {
        Readiness::Ready
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountView {
    pub account: Account,
    pub observation: Option<Observation>,
    pub readiness: Readiness,
    pub active: bool,
    pub sessions: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub at_ms: i64,
    pub provider: Provider,
    pub from: Option<String>,
    pub to: Option<String>,
    pub reason: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HandoffStatus {
    Prepared,
    Delivered,
    Completed,
    ReviewRequired,
    Recovered,
}
impl fmt::Display for HandoffStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Prepared => "Context saved · awaiting delivery",
            Self::Delivered => "Context delivered · awaiting completion",
            Self::Completed => "Context delivered · turn completed",
            Self::ReviewRequired => "Interrupted · review required",
            Self::Recovered => "Recovery reviewed by user",
        })
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Handoff {
    pub id: String,
    pub conversation: String,
    pub at_ms: i64,
    pub from_provider: Provider,
    pub from_account: String,
    pub to_provider: Provider,
    pub to_account: String,
    pub completed_turns: usize,
    pub context_bytes: usize,
    pub status: HandoffStatus,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub accounts: Vec<AccountView>,
    pub policy: Policy,
    pub events: Vec<Event>,
    #[serde(default)]
    pub handoffs: Vec<Handoff>,
    pub service_seen_at_ms: Option<i64>,
    pub now_ms: i64,
}
impl Snapshot {
    pub fn service_running(&self) -> bool {
        self.service_seen_at_ms.is_some_and(|t| {
            t > 0 && t <= self.now_ms + 5000 && self.now_ms.saturating_sub(t) < 10000
        })
    }
    /// Returns `Some(total_tpm)` if at least one observation is fresh at `now` with a finite non-negative rate.
    /// Uses saturating finite addition so `f64::MAX + f64::MAX` never overflows to `+Inf` or collapses to `0.0`.
    pub fn burn_at(&self, now: i64) -> Option<f64> {
        let max_age = self.policy.stale_after_secs as i64 * 1000;
        let mut any_fresh = false;
        let mut sum = 0.0f64;
        for o in self.accounts.iter().filter_map(|a| a.observation.as_ref()) {
            if o.observed_at_ms > 0
                && o.observed_at_ms <= now.saturating_add(5000)
                && now.saturating_sub(o.observed_at_ms) <= max_age
                && o.tokens_per_minute.is_finite()
                && o.tokens_per_minute >= 0.0
            {
                any_fresh = true;
                let next = sum + o.tokens_per_minute;
                sum = if next.is_finite() { next } else { f64::MAX };
            }
        }
        any_fresh.then_some(sum)
    }
    pub fn burn(&self) -> f64 {
        self.burn_at(self.now_ms).unwrap_or(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_work_type_rules_validate_and_omit_when_empty() {
        let default_policy = Policy::default();
        default_policy.validate().unwrap();
        let json = serde_json::to_string(&default_policy).unwrap();
        assert!(!json.contains("work_type_rules"));

        let mut dup_target = Policy::default();
        dup_target.work_type_rules.push(WorkTypeRule {
            work_type: WorkType::Coding,
            preferred_targets: vec!["claude:work".into(), "claude:work".into()],
            min_context_tokens: Some(32_768),
            prefer_local: false,
            enabled: false,
        });
        assert!(dup_target.validate().is_err());

        let mut blank_target = Policy::default();
        blank_target.work_type_rules.push(WorkTypeRule {
            work_type: WorkType::FastTriage,
            preferred_targets: vec!["   ".into()],
            min_context_tokens: None,
            prefer_local: false,
            enabled: false,
        });
        assert!(blank_target.validate().is_err());

        let mut tiny_ctx = Policy::default();
        tiny_ctx.work_type_rules.push(WorkTypeRule {
            work_type: WorkType::DeepReasoning,
            preferred_targets: vec!["codex:work".into()],
            min_context_tokens: Some(64),
            prefer_local: false,
            enabled: false,
        });
        assert!(tiny_ctx.validate().is_err());

        let mut valid = Policy::default();
        valid.work_type_rules.push(WorkTypeRule {
            work_type: WorkType::LongContext,
            preferred_targets: vec!["openrouter:anthropic/claude-sonnet-4".into()],
            min_context_tokens: Some(200_000),
            prefer_local: false,
            enabled: false,
        });
        valid.validate().unwrap();
    }

    #[test]
    fn normalize_account_id_accepts_mixed_case_and_rejects_hostile_inputs() {
        assert_eq!(
            normalize_account_id("TokenBurner000").unwrap(),
            "tokenburner000"
        );
        assert_eq!(
            normalize_account_id("  Token_Burner 000  ").unwrap(),
            "token-burner-000"
        );
        assert_eq!(
            normalize_account_id("Work---Account_1").unwrap(),
            "work-account-1"
        );
        assert_eq!(normalize_account_id("work-claude").unwrap(), "work-claude");

        for bad in [
            "",
            "   ",
            "-x",
            "_x",
            "---",
            "../escape",
            "a/b",
            "a\\b",
            "foo.bar",
            "tok@1",
            "CON",
            "lpt1",
            "x\0y",
            &"a".repeat(49),
        ] {
            assert!(
                normalize_account_id(bad).is_err(),
                "expected rejection for {bad:?}"
            );
        }
    }

    #[test]
    fn celebration_level_labels_display_and_serde() {
        assert_eq!(CelebrationLevel::default(), CelebrationLevel::Full);
        assert_eq!(
            CelebrationLevel::ALL,
            [
                CelebrationLevel::Full,
                CelebrationLevel::Subtle,
                CelebrationLevel::Off
            ]
        );
        for (level, label, wire) in [
            (CelebrationLevel::Full, "Full", "\"full\""),
            (CelebrationLevel::Subtle, "Subtle", "\"subtle\""),
            (CelebrationLevel::Off, "Off", "\"off\""),
        ] {
            assert_eq!(level.label(), label);
            assert_eq!(level.to_string(), label);
            assert!(!level.description().is_empty());
            assert_eq!(level.is_default(), level == CelebrationLevel::Full);
            assert_eq!(serde_json::to_string(&level).unwrap(), wire);
            assert_eq!(
                serde_json::from_str::<CelebrationLevel>(wire).unwrap(),
                level
            );
        }
    }

    #[test]
    fn milestone_records_validate_boundaries_and_reject_hostile_values() {
        let default_rec = MilestoneRecords::default();
        assert!(default_rec.is_default());
        default_rec.validate().unwrap();

        let max_valid = MilestoneRecords {
            best_tpm: 1_000_000_000_000.0,
            highest_token_tier: 1_000_000_000_000_000,
            highest_streak_tier: 36_500,
            dragon_breath_hearth: true,
            ..Default::default()
        };
        assert!(!max_valid.is_default());
        max_valid.validate().unwrap();

        // Celebration history caps cleanly at MAX_CELEBRATION_HISTORY and preserves newest-first order.
        let mut hist_rec = MilestoneRecords::default();
        for i in 0..(MAX_CELEBRATION_HISTORY + 15) {
            hist_rec.record_celebration_event(CelebrationEventRecord {
                slug: "personal-best".into(),
                headline: format!("PB #{i}\x1b[31m"),
                badge: "500k tok/min".into(),
                detail: "Overhead PR locked out".into(),
                triggered_at_ms: 1_700_000_000_000 + (i as i64) * 1_000,
                live_burn_tpm: 500_000.0 + i as f64,
                cumulative_tokens: 1_000_000,
                accounts_monitored: 6,
                accounts_ready: 5,
                providers_active: 3,
                maestro_agents_total: 12,
                maestro_agents_running: 4,
                streak_days: 9,
            });
        }
        assert_eq!(hist_rec.celebration_history.len(), MAX_CELEBRATION_HISTORY);
        assert_eq!(
            hist_rec.total_celebrations_triggered,
            (MAX_CELEBRATION_HISTORY + 15) as u64
        );
        assert_eq!(
            hist_rec.celebration_history[0].headline,
            format!("PB #{}", MAX_CELEBRATION_HISTORY + 14)
        );
        assert_eq!(hist_rec.celebration_stats["personal-best"].count, 115);
        hist_rec.validate().unwrap();

        let bad_records = [
            MilestoneRecords {
                best_tpm: f64::NAN,
                ..Default::default()
            },
            MilestoneRecords {
                best_tpm: f64::INFINITY,
                ..Default::default()
            },
            MilestoneRecords {
                best_tpm: f64::NEG_INFINITY,
                ..Default::default()
            },
            MilestoneRecords {
                best_tpm: -0.01,
                ..Default::default()
            },
            MilestoneRecords {
                best_tpm: 1_000_000_000_000.5,
                ..Default::default()
            },
            MilestoneRecords {
                highest_token_tier: 1_000_000_000_000_001,
                ..Default::default()
            },
            MilestoneRecords {
                highest_streak_tier: 36_501,
                ..Default::default()
            },
        ];
        for bad in bad_records {
            assert!(bad.validate().is_err(), "expected rejection for {bad:?}");
        }
    }

    #[test]
    fn milestone_streak_hearth_tier_boundaries_and_dragon_breath_override() {
        for (days, dragon_breath, expected) in [
            (0, false, 0),
            (6, false, 0),
            (7, false, 1),
            (29, false, 1),
            (30, false, 2),
            (99, false, 2),
            (100, false, 3),
            (365, false, 3),
            (0, true, 3),
            (6, true, 3),
            (7, true, 3),
            (30, true, 3),
            (99, true, 3),
            (100, true, 3),
        ] {
            assert_eq!(
                MilestoneRecords::streak_hearth_tier(days, dragon_breath),
                expected,
                "days={days}, dragon_breath={dragon_breath}"
            );
        }
    }

    #[test]
    fn desktop_preferences_backwards_compat_and_compact_defaults_for_celebrations() {
        let legacy: DesktopPreferences =
            serde_json::from_str(r#"{"theme":"graphite","motion":true}"#).unwrap();
        assert_eq!(legacy.celebration_level, CelebrationLevel::Full);
        assert_eq!(legacy.milestone_records, MilestoneRecords::default());
        legacy.validate().unwrap();

        let serialized = serde_json::to_string(&legacy).unwrap();
        assert!(!serialized.contains("celebration_level"));
        assert!(!serialized.contains("milestone_records"));
    }
}
