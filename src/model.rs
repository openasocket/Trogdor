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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChartPreferences {
    pub usage_burn: TimeSeriesViz,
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

pub const MIN_STANDBY_QUOTA_SECS: u64 = 900;
pub const DEFAULT_STANDBY_QUOTA_SECS: u64 = 86_400;
pub const MAX_STANDBY_QUOTA_SECS: u64 = 86_400;
pub const STANDBY_QUOTA_PRESETS: &[(u64, &str)] =
    &[(900, "15m"), (3_600, "1h"), (21_600, "6h"), (86_400, "24h")];

pub fn validate_standby_quota_secs(secs: u64) -> Result<()> {
    ensure!(
        (MIN_STANDBY_QUOTA_SECS..=MAX_STANDBY_QUOTA_SECS).contains(&secs),
        "Standby quota interval must be between 15 minutes and 24 hours."
    );
    Ok(())
}

fn default_standby_quota_secs() -> u64 {
    DEFAULT_STANDBY_QUOTA_SECS
}

fn is_default_standby_quota_secs(secs: &u64) -> bool {
    *secs == DEFAULT_STANDBY_QUOTA_SECS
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
    #[serde(default, skip_serializing_if = "ChartPreferences::is_default")]
    pub charts: ChartPreferences,
}
impl Default for DesktopPreferences {
    fn default() -> Self {
        Self {
            theme: DesktopTheme::default(),
            motion: true,
            music: MusicPreferences::default(),
            fire: FirePreferences::default(),
            menu_bar: true,
            burnination_splash: true,
            auto_check_updates: true,
            update_channel: crate::updater::UpdateChannel::default(),
            refresh: Default::default(),
            standby_quota_secs: DEFAULT_STANDBY_QUOTA_SECS,
            charts: ChartPreferences::default(),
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
        }
    }
}
impl Policy {
    pub fn permits(&self, provider: Provider) -> bool {
        !self.excluded_providers.contains(&provider)
            && (self.provider_order.is_empty() || self.provider_order.contains(&provider))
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
    if o.windows
        .iter()
        .any(|w| w.used_pct >= policy.threshold(&w.key))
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
        .any(|w| w.used_pct >= policy.threshold(&w.key))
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
}
