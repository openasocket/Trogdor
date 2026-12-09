//! Milestone Celebrations Engine:
//! pure clock-injected state machine (`CelebrationState`), deterministic capture frames
//! (`CaptureFrozen(f32)`), 10 distinct GPU/WGSL-rendered milestone celebrations across
//! all 5 native themes, reduced-motion & `CelebrationLevel::{Full, Subtle, Off}` support,
//! and non-blocking Tier 2/3 flourishes.

use super::appearance::{
    Colors, compact, font_mono_bold, font_semibold, primary, sanitize_display, secondary,
};
use iced::{
    Alignment, Border, Color, Element, Fill, Font, Rectangle, Shadow, Vector,
    font::Weight,
    mouse, wgpu,
    widget::{Space, button, column, container, mouse_area, opaque, row, shader, stack, text},
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use trogdor::model::{CelebrationLevel, DesktopTheme};

pub const STARTUP_SETTLE: Duration = Duration::from_secs(3);
pub const SPECTACLE_COOLDOWN: Duration = Duration::from_secs(300);
pub const FLOURISH_COOLDOWN: Duration = Duration::from_secs(45);

pub const TOKEN_MILESTONES: [u64; 3] = [100_000_000, 1_000_000_000, 10_000_000_000];
pub const PERSONAL_BEST_LADDER: [f64; 5] =
    [250_000.0, 500_000.0, 1_000_000.0, 2_500_000.0, 5_000_000.0];
pub const PLASMA_OVERDRIVE_TPM: f64 = 5_000_000.0;
pub const MAX_PERSONAL_BEST_TPM: f64 = 1_000_000_000_000.0;
pub const STREAK_MILESTONES: [u32; 3] = [7, 30, 100];

const MAX_SHADER_SLOTS: usize = 8;
const MAX_HEADLINE_CHARS: usize = 64;
const MAX_DETAIL_CHARS: usize = 140;
const MAX_BADGE_CHARS: usize = 36;

/// All 10 in-app milestone celebrations, ordered from Tier 1 spectacles to Tier 2/3 flourishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CelebrationKind {
    /// Tier 1 (3.8s, dismissible): Panoramic silhouetted thatched-roof cottages along the bottom
    /// swept by a glowing dragon fireball arc, burning roofs, rising ember columns & ash flakes.
    ThatchedRoofCottages,
    /// Tier 1/2 (2.8s, dismissible): Molten concentric shockwave ring + jagged crackling
    /// "Consummate V's" ember lightning strokes + personal-best badge.
    PersonalBest,
    /// Tier 1 (4.2s, dismissible): White-blue Planckian plasma overdrive spectacle (5M+ tok/min)
    /// with twin plasma shockwaves and high-velocity cyan-white-violet micro-sparks.
    PlasmaOverdrive,
    /// Tier 1/2 (3.0s, dismissible): Cooling Phoenix Rebirth — dark charred ash lifts off,
    /// inverts into emerald/cyan rising rebirth sparks, and an expanding 0%->100% ring snaps shut.
    PhoenixRebirth,
    /// Tier 2 (1.8s, non-blocking): Ignition Relay — glowing ember comet arc launching from left
    /// (Account A) on a parabolic trajectory to right (Account B), bursting into a landing spark ring.
    IgnitionRelay,
    /// Tier 2 (1.6s, non-blocking): Runway Ignition Wave — staggered left-to-right border flare
    /// nodes along top/bottom perimeter locking into an all-systems-green pulse.
    RunwayIgnition,
    /// Tier 2 (1.5s, non-blocking): Forge Glint — diagonal forged metallic sheen + 8-spark
    /// forge-hammer starburst celebrating newly discovered banked reset credits.
    ForgeGlint,
    /// Tier 2 (2.2s, non-blocking): Streak Hearth Upgrade — tiered 7d/30d/100d Dragon Breath
    /// twin-plume ember emblem celebrating consecutive active coding days.
    StreakUpgrade,
    /// Tier 3 (2.0s, non-blocking): Thermal Convection preview/flourish — rising thermal spark
    /// motes + heat shimmer column showing live burn convection overdrive.
    ThermalConvection,
    /// Tier 2/3 (1.6s, non-blocking): Forge Cooldown Steam — translucent curling cooling-steam
    /// wisps rising from an amber-to-emerald ready badge (+ triggers tray/menu-bar ember pulse).
    CooldownSteam,
}

impl CelebrationKind {
    pub const ALL: [Self; 10] = [
        Self::ThatchedRoofCottages,
        Self::PersonalBest,
        Self::PlasmaOverdrive,
        Self::PhoenixRebirth,
        Self::IgnitionRelay,
        Self::RunwayIgnition,
        Self::ForgeGlint,
        Self::StreakUpgrade,
        Self::ThermalConvection,
        Self::CooldownSteam,
    ];

    const fn index(self) -> usize {
        match self {
            Self::ThatchedRoofCottages => 0,
            Self::PersonalBest => 1,
            Self::PlasmaOverdrive => 2,
            Self::PhoenixRebirth => 3,
            Self::IgnitionRelay => 4,
            Self::RunwayIgnition => 5,
            Self::ForgeGlint => 6,
            Self::StreakUpgrade => 7,
            Self::ThermalConvection => 8,
            Self::CooldownSteam => 9,
        }
    }

    #[allow(dead_code)]
    pub fn slug(self) -> &'static str {
        match self {
            Self::ThatchedRoofCottages => "cottages",
            Self::PersonalBest => "personal-best",
            Self::PlasmaOverdrive => "plasma",
            Self::PhoenixRebirth => "phoenix",
            Self::IgnitionRelay => "relay",
            Self::RunwayIgnition => "runway",
            Self::ForgeGlint => "forge-glint",
            Self::StreakUpgrade => "streak",
            Self::ThermalConvection => "convection",
            Self::CooldownSteam => "cooldown-steam",
        }
    }

    #[allow(dead_code)]
    pub fn from_slug(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cottages" | "thatched-roof-cottages" | "thatched_roof_cottages" => {
                Some(Self::ThatchedRoofCottages)
            }
            "personal-best" | "personal_best" | "pb" => Some(Self::PersonalBest),
            "plasma" | "plasma-overdrive" | "plasma_overdrive" => Some(Self::PlasmaOverdrive),
            "phoenix" | "phoenix-rebirth" | "phoenix_rebirth" => Some(Self::PhoenixRebirth),
            "relay" | "ignition-relay" | "ignition_relay" => Some(Self::IgnitionRelay),
            "runway" | "runway-ignition" | "runway_ignition" => Some(Self::RunwayIgnition),
            "forge-glint" | "forge_glint" | "glint" => Some(Self::ForgeGlint),
            "streak" | "streak-upgrade" | "streak_upgrade" => Some(Self::StreakUpgrade),
            "convection" | "thermal-convection" | "thermal_convection" => {
                Some(Self::ThermalConvection)
            }
            "cooldown-steam" | "cooldown_steam" | "steam" => Some(Self::CooldownSteam),
            _ => None,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::ThatchedRoofCottages => "Thatched-Roof Cottages",
            Self::PersonalBest => "Personal Best · Consummate V's",
            Self::PlasmaOverdrive => "Plasma Overdrive (5M+)",
            Self::PhoenixRebirth => "Phoenix Rebirth",
            Self::IgnitionRelay => "Ignition Relay",
            Self::RunwayIgnition => "Runway Ignition Wave",
            Self::ForgeGlint => "Forge Glint",
            Self::StreakUpgrade => "Streak Hearth Upgrade",
            Self::ThermalConvection => "Thermal Convection",
            Self::CooldownSteam => "Forge Cooldown Steam",
        }
    }

    pub fn trigger_hint(self) -> &'static str {
        match self {
            Self::ThatchedRoofCottages => "100M / 1B / 10B cumulative tokens",
            Self::PersonalBest => "New peak tok/min record",
            Self::PlasmaOverdrive => "Sustained 5M+ tok/min burn",
            Self::PhoenixRebirth => "Exhausted quota resets to 100%",
            Self::IgnitionRelay => "Automatic handoff to a fresh account",
            Self::RunwayIgnition => "All configured accounts online & green",
            Self::ForgeGlint => "New banked quota reset credits found",
            Self::StreakUpgrade => "7d / 30d / 100d active coding streak",
            Self::ThermalConvection => "Live burn convection overdrive",
            Self::CooldownSteam => "Cooldown finished; account ready",
        }
    }

    pub fn is_spectacle(self) -> bool {
        matches!(
            self,
            Self::ThatchedRoofCottages
                | Self::PersonalBest
                | Self::PlasmaOverdrive
                | Self::PhoenixRebirth
        )
    }

    pub fn duration(self, reduced_motion: bool) -> Duration {
        let ms = if reduced_motion {
            match self {
                Self::ThatchedRoofCottages => 2_500,
                Self::PersonalBest => 2_200,
                Self::PlasmaOverdrive => 2_600,
                Self::PhoenixRebirth => 2_200,
                Self::IgnitionRelay => 1_500,
                Self::RunwayIgnition => 1_400,
                Self::ForgeGlint => 1_400,
                Self::StreakUpgrade => 1_800,
                Self::ThermalConvection => 1_600,
                Self::CooldownSteam => 1_400,
            }
        } else {
            match self {
                Self::ThatchedRoofCottages => 3_800,
                Self::PersonalBest => 2_800,
                Self::PlasmaOverdrive => 4_200,
                Self::PhoenixRebirth => 3_000,
                Self::IgnitionRelay => 1_800,
                Self::RunwayIgnition => 1_600,
                Self::ForgeGlint => 1_500,
                Self::StreakUpgrade => 2_200,
                Self::ThermalConvection => 2_000,
                Self::CooldownSteam => 1_600,
            }
        };
        Duration::from_millis(ms)
    }

    pub fn default_capture_time_secs(self) -> f32 {
        match self {
            Self::ThatchedRoofCottages => 2.05,
            Self::PersonalBest => 1.15,
            Self::PlasmaOverdrive => 1.85,
            Self::PhoenixRebirth => 1.55,
            Self::IgnitionRelay => 0.92,
            Self::RunwayIgnition => 0.95,
            Self::ForgeGlint => 0.72,
            Self::StreakUpgrade => 1.05,
            Self::ThermalConvection => 0.95,
            Self::CooldownSteam => 0.78,
        }
    }

    pub fn sample_preview_payload(self) -> CelebrationPayload {
        match self {
            Self::ThatchedRoofCottages => CelebrationPayload::new(
                "1B TOKENS BURNINATED",
                "Thatched-roof token cottages never stood a chance.",
                "1B Milestone",
            ),
            Self::PersonalBest => CelebrationPayload::new(
                "NEW PERSONAL BEST",
                "Consummate V's locked in — fastest sustained burn yet.",
                "1.68M tok/min",
            ),
            Self::PlasmaOverdrive => CelebrationPayload::new(
                "PLASMA OVERDRIVE",
                "Planckian white-blue throughput across active sessions.",
                "5.42M tok/min",
            ),
            Self::PhoenixRebirth => CelebrationPayload::new(
                "PHOENIX REBIRTH",
                "Claude Pro quota cleared cooldown and snapped back to 100%.",
                "100% Ready",
            ),
            Self::IgnitionRelay => CelebrationPayload::new(
                "IGNITION RELAY",
                "Handed off cleanly from Claude Primary to Codex Reserve.",
                "Auto-Handoff",
            ),
            Self::RunwayIgnition => CelebrationPayload::new(
                "ALL RUNWAYS GREEN",
                "Every configured account verified online with fresh headroom.",
                "4 / 4 Online",
            ),
            Self::ForgeGlint => CelebrationPayload::new(
                "RESET CREDITS BANKED",
                "Fresh quota reset headroom detected and added to your runway.",
                "+2 Credits",
            ),
            Self::StreakUpgrade => CelebrationPayload::new(
                "30-DAY STREAK HEARTH",
                "Thirty consecutive days stoking the Dragon Breath hearth.",
                "30D Streak",
            ),
            Self::ThermalConvection => CelebrationPayload::new(
                "THERMAL CONVECTION",
                "Live token burn rising through convection overdrive bands.",
                "Overdrive",
            ),
            Self::CooldownSteam => CelebrationPayload::new(
                "COOLDOWN COMPLETE",
                "Codex Reserve cooled down and returned to ready status.",
                "Ready",
            ),
        }
    }

    fn cooldown(self) -> Duration {
        if self.is_spectacle() {
            SPECTACLE_COOLDOWN
        } else {
            FLOURISH_COOLDOWN
        }
    }

    fn kicker(self) -> &'static str {
        match self {
            Self::ThatchedRoofCottages => "CUMULATIVE TOKEN MILESTONE",
            Self::PersonalBest => "PEAK VELOCITY RECORD",
            Self::PlasmaOverdrive => "5M+ TOK/MIN OVERDRIVE",
            Self::PhoenixRebirth => "QUOTA RESET RESTORED",
            Self::IgnitionRelay => "SESSION RELAY",
            Self::RunwayIgnition => "FLEET STATUS",
            Self::ForgeGlint => "BANKED HEADROOM",
            Self::StreakUpgrade => "HEARTH STREAK",
            Self::ThermalConvection => "THERMAL BURN",
            Self::CooldownSteam => "ACCOUNT READY",
        }
    }
}

/// Sanitized, bounded user-facing copy for a milestone celebration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CelebrationPayload {
    pub headline: String,
    pub detail: String,
    pub badge: String,
}

impl CelebrationPayload {
    pub fn new(headline: impl AsRef<str>, detail: impl AsRef<str>, badge: impl AsRef<str>) -> Self {
        Self {
            headline: compact(headline.as_ref(), MAX_HEADLINE_CHARS),
            detail: compact(detail.as_ref(), MAX_DETAIL_CHARS),
            badge: sanitize_display(&compact(badge.as_ref(), MAX_BADGE_CHARS), MAX_BADGE_CHARS),
        }
    }

    pub fn sanitized(self) -> Self {
        Self::new(&self.headline, &self.detail, &self.badge)
    }

    fn with_preview_tag(self) -> Self {
        let clean = self.sanitized();
        let badge = if clean.badge.is_empty() {
            "Preview".to_string()
        } else if clean.badge.contains("Preview") {
            clean.badge
        } else {
            compact(&format!("{} · Preview", clean.badge), MAX_BADGE_CHARS)
        };
        Self { badge, ..clean }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CelebrationMode {
    Animated,
    SubtleToast,
    StaticReducedMotion,
    CaptureFrozen(f32),
}

#[derive(Debug, Clone)]
pub struct ActiveCelebration {
    pub kind: CelebrationKind,
    pub payload: CelebrationPayload,
    pub mode: CelebrationMode,
    pub generation: u64,
    pub started_at: Instant,
    pub ends_at: Instant,
    pub is_preview: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CelebrationDeadline {
    pub generation: u64,
    pub duration: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CelebrationCtx {
    pub level: CelebrationLevel,
    pub motion: bool,
    pub focused: bool,
    pub setup_open: bool,
    pub demo: bool,
    pub capture: bool,
    pub initial_polls_pending: bool,
}

/// Pure clock-injected celebration state machine with fixed-size per-kind cooldowns.
#[derive(Debug, Clone)]
pub struct CelebrationState {
    settle_until: Instant,
    settled: bool,
    active: Option<ActiveCelebration>,
    cooldowns: [Option<Instant>; CelebrationKind::ALL.len()],
    next_generation: u64,
}

impl CelebrationState {
    pub fn new(now: Instant) -> Self {
        Self {
            settle_until: now + STARTUP_SETTLE,
            settled: false,
            active: None,
            cooldowns: [None; CelebrationKind::ALL.len()],
            next_generation: 1,
        }
    }

    pub fn settle(&mut self, now: Instant, initial_polls_pending: bool) {
        if !self.settled && !initial_polls_pending && now >= self.settle_until {
            self.settled = true;
        }
    }

    pub fn is_settled(&self) -> bool {
        self.settled
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// True ONLY when an active celebration is driving a live animated loop
    /// (guarantees 0% idle animation timer CPU when idle, SubtleToast, reduced-motion, or frozen).
    pub fn is_animating(&self) -> bool {
        matches!(
            &self.active,
            Some(ActiveCelebration {
                mode: CelebrationMode::Animated,
                ..
            })
        )
    }

    pub fn active(&self) -> Option<&ActiveCelebration> {
        self.active.as_ref()
    }

    pub fn elapsed_secs(&self, now: Instant) -> f32 {
        match &self.active {
            Some(active) => {
                let max_secs = active.kind.duration(false).as_secs_f32();
                match active.mode {
                    CelebrationMode::CaptureFrozen(secs) => {
                        if secs.is_finite() {
                            secs.clamp(0.0, max_secs)
                        } else {
                            active.kind.default_capture_time_secs()
                        }
                    }
                    CelebrationMode::Animated
                    | CelebrationMode::SubtleToast
                    | CelebrationMode::StaticReducedMotion => {
                        let span = active
                            .ends_at
                            .saturating_duration_since(active.started_at)
                            .as_secs_f32()
                            .max(0.001);
                        now.saturating_duration_since(active.started_at)
                            .as_secs_f32()
                            .clamp(0.0, span)
                    }
                }
            }
            None => 0.0,
        }
    }

    /// Attempt to trigger a live milestone celebration subject to settling, suppression guards,
    /// per-kind cooldowns, and Tier 1 vs Tier 2/3 priority rules.
    pub fn trigger(
        &mut self,
        kind: CelebrationKind,
        payload: CelebrationPayload,
        ctx: CelebrationCtx,
        now: Instant,
    ) -> Option<CelebrationDeadline> {
        // Clear any expired live celebration before evaluating priority.
        if let Some(curr) = &self.active
            && !matches!(curr.mode, CelebrationMode::CaptureFrozen(_))
            && now >= curr.ends_at
        {
            self.active = None;
        }

        if !self.settled
            || ctx.demo
            || ctx.capture
            || ctx.setup_open
            || !ctx.focused
            || ctx.level == CelebrationLevel::Off
        {
            return None;
        }

        // Per-kind cooldown gate.
        if self.cooldowns[kind.index()].is_some_and(|until| now < until) {
            return None;
        }

        // Priority gate: never interrupt capture or an active Settings preview;
        // Tier 1 stays uninterrupted until dismissed/expired; Tier 2/3 never stomps any
        // active celebration (Tier 1 or Tier 2/3), while Tier 1 supersedes an active Tier 2/3.
        if let Some(curr) = &self.active {
            if matches!(curr.mode, CelebrationMode::CaptureFrozen(_)) || curr.is_preview {
                return None;
            }
            if curr.kind.is_spectacle() || !kind.is_spectacle() {
                return None;
            }
        }

        let mode = match ctx.level {
            CelebrationLevel::Off => return None,
            CelebrationLevel::Subtle => CelebrationMode::SubtleToast,
            CelebrationLevel::Full => {
                if ctx.motion {
                    CelebrationMode::Animated
                } else {
                    CelebrationMode::StaticReducedMotion
                }
            }
        };

        let reduced = !matches!(mode, CelebrationMode::Animated);
        let duration = kind.duration(reduced);
        let generation = self.alloc_gen();
        self.cooldowns[kind.index()] = Some(now + kind.cooldown());
        self.active = Some(ActiveCelebration {
            kind,
            payload: payload.sanitized(),
            mode,
            generation,
            started_at: now,
            ends_at: now + duration,
            is_preview: false,
        });

        Some(CelebrationDeadline {
            generation,
            duration,
        })
    }

    /// On-demand Settings preview: always plays even when `level == Off`, unsettled, or cooling down,
    /// without mutating cooldowns or settling state.
    pub fn trigger_preview(
        &mut self,
        kind: CelebrationKind,
        motion: bool,
        level: CelebrationLevel,
        now: Instant,
    ) -> CelebrationDeadline {
        let _ = level;
        let mode = if motion {
            CelebrationMode::Animated
        } else {
            CelebrationMode::StaticReducedMotion
        };
        let duration = kind.duration(!motion);
        let generation = self.alloc_gen();
        self.active = Some(ActiveCelebration {
            kind,
            payload: kind.sample_preview_payload().with_preview_tag(),
            mode,
            generation,
            started_at: now,
            ends_at: now + duration,
            is_preview: true,
        });
        CelebrationDeadline {
            generation,
            duration,
        }
    }

    /// Deterministic frozen frame for `--capture-view celebration-<slug>`.
    pub fn freeze_for_capture(
        &mut self,
        kind: CelebrationKind,
        at_secs: Option<f32>,
        now: Instant,
    ) {
        let max_secs = kind.duration(false).as_secs_f32();
        let secs = at_secs
            .filter(|s| s.is_finite())
            .unwrap_or_else(|| kind.default_capture_time_secs())
            .clamp(0.0, max_secs);
        let generation = self.alloc_gen();
        let duration = kind.duration(false);
        self.active = Some(ActiveCelebration {
            kind,
            payload: kind.sample_preview_payload().sanitized(),
            mode: CelebrationMode::CaptureFrozen(secs),
            generation,
            started_at: now,
            ends_at: now + duration,
            is_preview: false,
        });
    }

    pub fn dismiss(&mut self, _now: Instant) {
        self.active = None;
    }

    pub fn expire(&mut self, generation: u64, _now: Instant) -> bool {
        let matches_gen = matches!(
            &self.active,
            Some(active)
                if active.generation == generation
                    && !matches!(active.mode, CelebrationMode::CaptureFrozen(_))
        );
        if matches_gen {
            self.active = None;
            true
        } else {
            false
        }
    }

    pub fn on_frame(&mut self, now: Instant) -> bool {
        let expired = matches!(
            &self.active,
            Some(ActiveCelebration {
                mode: CelebrationMode::Animated,
                ends_at,
                ..
            }) if now >= *ends_at
        );
        if expired {
            self.active = None;
            true
        } else {
            false
        }
    }

    pub fn on_motion_changed(&mut self, motion: bool) {
        if !motion
            && let Some(active) = &mut self.active
            && active.mode == CelebrationMode::Animated
        {
            active.mode = CelebrationMode::StaticReducedMotion;
        }
    }

    pub fn on_focus_changed(&mut self, focused: bool, now: Instant) {
        if focused
            && let Some(active) = &self.active
            && !matches!(active.mode, CelebrationMode::CaptureFrozen(_))
            && now >= active.ends_at
        {
            self.active = None;
        }
    }

    fn alloc_gen(&mut self) -> u64 {
        let g = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        g
    }
}

// ============================================================================
// Pure Deterministic Milestone Calculators (NaN / Inf Safe)
// ============================================================================

/// Returns the highest token tier crossed above `highest_seen` that is `<= total_tokens`.
pub fn next_crossed_token_tier(total_tokens: u64, highest_seen: u64) -> Option<u64> {
    TOKEN_MILESTONES
        .iter()
        .copied()
        .filter(|&tier| tier <= total_tokens && tier > highest_seen)
        .max()
}

/// Returns the highest streak milestone crossed above `highest_seen` that is `<= streak_days`.
pub fn next_crossed_streak_tier(streak_days: u32, highest_seen: u32) -> Option<u32> {
    STREAK_MILESTONES
        .iter()
        .copied()
        .filter(|&tier| tier <= streak_days && tier > highest_seen)
        .max()
}

/// Evaluates whether `live_tpm` sets a meaningful new personal best over `prior_best`.
/// Requires finite `250_000.0 <= live_tpm <= 1_000_000_000_000.0` (matching
/// `MilestoneRecords::validate()`) AND either crossing a new ladder rung or beating
/// `prior_best` by more than 5% (preventing noisy jitter spam).
pub fn check_personal_best(live_tpm: f64, prior_best: f64) -> Option<f64> {
    let min_rung = PERSONAL_BEST_LADDER[0];
    if !live_tpm.is_finite() || live_tpm < min_rung || live_tpm > MAX_PERSONAL_BEST_TPM {
        return None;
    }
    let clean_prior = if prior_best.is_finite() && prior_best > 0.0 {
        prior_best
    } else {
        0.0
    };
    if live_tpm <= clean_prior {
        return None;
    }
    let crossed_rung = PERSONAL_BEST_LADDER
        .iter()
        .any(|&rung| clean_prior < rung && live_tpm >= rung);
    let beats_margin = clean_prior > 0.0 && live_tpm > clean_prior * 1.05;
    if crossed_rung || beats_margin {
        Some(live_tpm)
    } else {
        None
    }
}

/// Compact human-readable token milestone label (e.g. `"100M"`, `"1B"`, `"10B"`).
pub fn format_token_milestone(tokens: u64) -> String {
    fn fmt_unit(val: u64, unit: u64, suffix: char) -> String {
        if val.is_multiple_of(unit) {
            format!("{}{}", val / unit, suffix)
        } else {
            let scaled = (val as f64) / (unit as f64);
            let rounded = (scaled * 10.0).round() / 10.0;
            if (rounded - rounded.trunc()).abs() < 1e-6 {
                format!("{rounded:.0}{suffix}")
            } else {
                format!("{rounded:.1}{suffix}")
            }
        }
    }

    if tokens >= 1_000_000_000_000 {
        fmt_unit(tokens, 1_000_000_000_000, 'T')
    } else if tokens >= 1_000_000_000 {
        fmt_unit(tokens, 1_000_000_000, 'B')
    } else if tokens >= 1_000_000 {
        fmt_unit(tokens, 1_000_000, 'M')
    } else if tokens >= 1_000 {
        fmt_unit(tokens, 1_000, 'k')
    } else {
        tokens.to_string()
    }
}

// ============================================================================
// 5-Theme Palette Discipline (>= 7.0:1 HUD Contrast Across All Themes)
// ============================================================================

#[derive(Debug, Clone, Copy)]
struct CelebrationPalette {
    veil: Color,
    card_bg: Color,
    card_ink: Color,
    card_muted: Color,
    card_border: Color,
    card_shadow: Color,
    pill_bg: Color,
    pill_border: Color,
    pill_ink: Color,
    primary: Color,
    secondary: Color,
    highlight: Color,
    emerald: Color,
    plasma: Color,
    silhouette: Color,
    window_glow: Color,
}

fn palette(theme: DesktopTheme) -> CelebrationPalette {
    match theme {
        DesktopTheme::Graphite => CelebrationPalette {
            veil: Color::from_rgba8(11, 14, 19, 0.72),
            card_bg: Color::from_rgb8(20, 25, 34),
            card_ink: Color::from_rgb8(245, 247, 251),
            card_muted: Color::from_rgb8(188, 200, 216),
            card_border: Color::from_rgb8(255, 167, 107),
            card_shadow: Color::from_rgba8(0, 0, 0, 0.48),
            pill_bg: Color::from_rgb8(38, 28, 22),
            pill_border: Color::from_rgb8(255, 176, 120),
            pill_ink: Color::from_rgb8(255, 224, 190),
            primary: Color::from_rgb8(255, 122, 36),
            secondary: Color::from_rgb8(255, 208, 102),
            highlight: Color::from_rgb8(255, 248, 228),
            emerald: Color::from_rgb8(82, 224, 158),
            plasma: Color::from_rgb8(110, 232, 255),
            silhouette: Color::from_rgb8(26, 32, 41),
            window_glow: Color::from_rgb8(255, 198, 92),
        },
        DesktopTheme::Midnight => CelebrationPalette {
            veil: Color::from_rgba8(8, 13, 26, 0.74),
            card_bg: Color::from_rgb8(14, 24, 43),
            card_ink: Color::from_rgb8(240, 246, 255),
            card_muted: Color::from_rgb8(186, 204, 232),
            card_border: Color::from_rgb8(143, 192, 255),
            card_shadow: Color::from_rgba8(0, 4, 16, 0.54),
            pill_bg: Color::from_rgb8(19, 38, 69),
            pill_border: Color::from_rgb8(108, 202, 255),
            pill_ink: Color::from_rgb8(214, 242, 255),
            primary: Color::from_rgb8(88, 184, 255),
            secondary: Color::from_rgb8(168, 236, 255),
            highlight: Color::from_rgb8(242, 251, 255),
            emerald: Color::from_rgb8(94, 232, 194),
            plasma: Color::from_rgb8(126, 168, 255),
            silhouette: Color::from_rgb8(13, 24, 44),
            window_glow: Color::from_rgb8(255, 206, 114),
        },
        DesktopTheme::Paper => CelebrationPalette {
            veil: Color::from_rgba8(234, 239, 245, 0.80),
            card_bg: Color::from_rgb8(255, 255, 255),
            card_ink: Color::from_rgb8(17, 24, 36),
            card_muted: Color::from_rgb8(54, 66, 82),
            card_border: Color::from_rgb8(164, 61, 18),
            card_shadow: Color::from_rgba8(15, 23, 41, 0.18),
            pill_bg: Color::from_rgb8(255, 241, 232),
            pill_border: Color::from_rgb8(164, 61, 18),
            pill_ink: Color::from_rgb8(124, 34, 6),
            primary: Color::from_rgb8(217, 61, 22),
            secondary: Color::from_rgb8(232, 139, 40),
            highlight: Color::from_rgb8(255, 244, 220),
            emerald: Color::from_rgb8(26, 127, 75),
            plasma: Color::from_rgb8(31, 111, 214),
            silhouette: Color::from_rgb8(37, 44, 56),
            window_glow: Color::from_rgb8(242, 166, 48),
        },
        DesktopTheme::DreSynth => CelebrationPalette {
            veil: Color::from_rgba8(13, 2, 33, 0.76),
            card_bg: Color::from_rgb8(18, 4, 43),
            card_ink: Color::from_rgb8(245, 238, 255),
            card_muted: Color::from_rgb8(200, 187, 232),
            card_border: Color::from_rgb8(0, 255, 204),
            card_shadow: Color::from_rgba8(4, 0, 16, 0.62),
            pill_bg: Color::from_rgb8(29, 7, 62),
            pill_border: Color::from_rgb8(0, 255, 204),
            pill_ink: Color::from_rgb8(212, 255, 245),
            primary: Color::from_rgb8(255, 68, 238),
            secondary: Color::from_rgb8(0, 255, 204),
            highlight: Color::from_rgb8(244, 255, 252),
            emerald: Color::from_rgb8(66, 255, 136),
            plasma: Color::from_rgb8(157, 107, 255),
            silhouette: Color::from_rgb8(20, 6, 46),
            window_glow: Color::from_rgb8(255, 230, 66),
        },
        DesktopTheme::Pedurple => CelebrationPalette {
            veil: Color::from_rgba8(20, 20, 26, 0.76),
            card_bg: Color::from_rgb8(28, 27, 36),
            card_ink: Color::from_rgb8(246, 245, 250),
            card_muted: Color::from_rgb8(196, 192, 210),
            card_border: Color::from_rgb8(176, 124, 255),
            card_shadow: Color::from_rgba8(0, 0, 10, 0.52),
            pill_bg: Color::from_rgb8(43, 31, 66),
            pill_border: Color::from_rgb8(176, 124, 255),
            pill_ink: Color::from_rgb8(239, 229, 255),
            primary: Color::from_rgb8(166, 107, 255),
            secondary: Color::from_rgb8(224, 184, 255),
            highlight: Color::from_rgb8(250, 242, 255),
            emerald: Color::from_rgb8(62, 207, 142),
            plasma: Color::from_rgb8(120, 212, 255),
            silhouette: Color::from_rgb8(35, 30, 48),
            window_glow: Color::from_rgb8(245, 182, 66),
        },
    }
}

fn kind_accent(kind: CelebrationKind, pal: CelebrationPalette) -> Color {
    match kind {
        CelebrationKind::PlasmaOverdrive => pal.plasma,
        CelebrationKind::PhoenixRebirth
        | CelebrationKind::RunwayIgnition
        | CelebrationKind::CooldownSteam => pal.emerald,
        CelebrationKind::ForgeGlint | CelebrationKind::StreakUpgrade => pal.secondary,
        CelebrationKind::ThatchedRoofCottages
        | CelebrationKind::PersonalBest
        | CelebrationKind::IgnitionRelay
        | CelebrationKind::ThermalConvection => pal.primary,
    }
}

fn color_vec(c: Color, is_srgb: bool) -> [f32; 4] {
    if is_srgb {
        c.into_linear()
    } else {
        [c.r, c.g, c.b, c.a]
    }
}

fn theme_mode_u32(theme: DesktopTheme) -> u32 {
    match theme {
        DesktopTheme::Graphite => 0,
        DesktopTheme::Midnight => 1,
        DesktopTheme::Paper => 2,
        DesktopTheme::DreSynth => 3,
        DesktopTheme::Pedurple => 4,
    }
}

// ============================================================================
// GPU / WGSL Milestone Canvas Shader (All 10 Distinct Custom Visuals)
// ============================================================================

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct CelebrationUniform {
    kind: u32,
    theme_mode: u32,
    is_paper: u32,
    is_static: u32,
    time: f32,
    duration: f32,
    width: f32,
    height: f32,
    primary: [f32; 4],
    secondary: [f32; 4],
    highlight: [f32; 4],
    emerald: [f32; 4],
    plasma: [f32; 4],
    silhouette: [f32; 4],
    window_glow: [f32; 4],
    veil: [f32; 4],
}

#[derive(Debug, Clone, Copy)]
struct CelebrationShader {
    kind: CelebrationKind,
    theme: DesktopTheme,
    time: f32,
    duration: f32,
    is_static: bool,
}

impl CelebrationShader {
    fn uniform(&self, bounds: Rectangle, is_srgb: bool) -> CelebrationUniform {
        let pal = palette(self.theme);
        let dur = if self.duration.is_finite() && self.duration > 0.05 {
            self.duration.clamp(0.05, 60.0)
        } else {
            self.kind.duration(false).as_secs_f32().clamp(0.05, 60.0)
        };
        let t = if self.time.is_finite() {
            self.time.clamp(0.0, dur)
        } else {
            self.kind.default_capture_time_secs().clamp(0.0, dur)
        };
        let w = if bounds.width.is_finite() {
            bounds.width.clamp(1.0, 16384.0)
        } else {
            1.0
        };
        let h = if bounds.height.is_finite() {
            bounds.height.clamp(1.0, 16384.0)
        } else {
            1.0
        };
        CelebrationUniform {
            kind: self.kind.index() as u32,
            theme_mode: theme_mode_u32(self.theme),
            is_paper: u32::from(self.theme == DesktopTheme::Paper),
            is_static: u32::from(self.is_static),
            time: t,
            duration: dur,
            width: w,
            height: h,
            primary: color_vec(pal.primary, is_srgb),
            secondary: color_vec(pal.secondary, is_srgb),
            highlight: color_vec(pal.highlight, is_srgb),
            emerald: color_vec(pal.emerald, is_srgb),
            plasma: color_vec(pal.plasma, is_srgb),
            silhouette: color_vec(pal.silhouette, is_srgb),
            window_glow: color_vec(pal.window_glow, is_srgb),
            veil: color_vec(pal.veil, is_srgb),
        }
    }
}

#[derive(Debug)]
struct CelebrationPrimitive {
    shader: CelebrationShader,
    slot: AtomicUsize,
}

impl<M> shader::Program<M> for CelebrationShader {
    type State = ();
    type Primitive = CelebrationPrimitive;

    fn draw(&self, _: &(), _: mouse::Cursor, _: Rectangle) -> CelebrationPrimitive {
        CelebrationPrimitive {
            shader: *self,
            slot: AtomicUsize::new(usize::MAX),
        }
    }
}

struct CelebrationPipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    slots: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    next_slot: usize,
    is_srgb: bool,
}

impl CelebrationPipeline {
    fn alloc_slot(&mut self, device: &wgpu::Device) -> usize {
        let idx = self.next_slot % MAX_SHADER_SLOTS;
        self.next_slot = self.next_slot.wrapping_add(1);
        if idx >= self.slots.len() {
            let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Celebration uniform"),
                size: std::mem::size_of::<CelebrationUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &self.layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                }],
            });
            self.slots.push((uniform, bind));
            self.slots.len() - 1
        } else {
            idx
        }
    }
}

impl shader::Pipeline for CelebrationPipeline {
    fn new(device: &wgpu::Device, _: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Trogdor milestone celebrations"),
            source: wgpu::ShaderSource::Wgsl(CELEBRATION_WGSL.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Trogdor milestone celebration pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vertex"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fragment"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        Self {
            pipeline,
            layout,
            slots: Vec::with_capacity(2),
            next_slot: 0,
            is_srgb: format.is_srgb(),
        }
    }
}

impl shader::Primitive for CelebrationPrimitive {
    type Pipeline = CelebrationPipeline;

    fn prepare(
        &self,
        pipeline: &mut CelebrationPipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        _: &shader::Viewport,
    ) {
        let valid = bounds.width.is_finite()
            && bounds.height.is_finite()
            && bounds.width >= 2.0
            && bounds.height >= 2.0;
        if !valid {
            self.slot.store(usize::MAX, Ordering::Release);
            return;
        }
        let idx = pipeline.alloc_slot(device);
        let u = self.shader.uniform(*bounds, pipeline.is_srgb);
        queue.write_buffer(&pipeline.slots[idx].0, 0, bytemuck::bytes_of(&u));
        self.slot.store(idx, Ordering::Release);
    }

    fn draw(&self, pipeline: &CelebrationPipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        let idx = self.slot.load(Ordering::Acquire);
        let Some((_, bind)) = pipeline.slots.get(idx) else {
            return false;
        };
        pass.set_pipeline(&pipeline.pipeline);
        pass.set_bind_group(0, bind, &[]);
        pass.draw(0..3, 0..1);
        true
    }
}

// ============================================================================
// Overlay View (Tier 1 Dismissible Spectacles + Tier 2/3 Non-Blocking Flourishes)
// ============================================================================

/// Renders the active milestone celebration overlay, or `None` when quiescent.
///
/// - Tier 1 spectacles (`is_spectacle() && mode != SubtleToast`) cover the viewport with a
///   dismissible backdrop scrim, editorial HUD card, and **Dismiss (Esc)** / **Turn off** controls.
/// - Tier 2/3 flourishes (and all `SubtleToast` notifications) render strictly non-blocking:
///   the workspace beneath remains 100% clickable, with only the compact floating pill intercepting
///   its own close (`×`) button.
pub fn overlay<'a, M: Clone + 'static>(
    state: &CelebrationState,
    elapsed_now: Instant,
    theme: DesktopTheme,
    _c: Colors,
    on_dismiss: M,
    on_set_off: M,
) -> Option<Element<'a, M>> {
    let active = state.active()?;
    let pal = palette(theme);
    let accent = kind_accent(active.kind, pal);
    let elapsed = state.elapsed_secs(elapsed_now);
    let duration_secs = active
        .ends_at
        .saturating_duration_since(active.started_at)
        .as_secs_f32()
        .max(0.1);

    let is_spectacle = active.kind.is_spectacle() && active.mode != CelebrationMode::SubtleToast;

    if is_spectacle {
        Some(spectacle_overlay(
            active,
            elapsed,
            duration_secs,
            theme,
            pal,
            accent,
            on_dismiss,
            on_set_off,
        ))
    } else {
        Some(flourish_overlay(
            active,
            elapsed,
            duration_secs,
            theme,
            pal,
            accent,
            on_dismiss,
        ))
    }
}

fn badge_pill<'a, M: 'a>(label: String, pal: CelebrationPalette) -> Element<'a, M> {
    container(
        text(label)
            .size(12)
            .font(font_mono_bold())
            .wrapping(iced::widget::text::Wrapping::None)
            .color(pal.pill_ink),
    )
    .padding([4, 10])
    .style(move |_| container::Style {
        background: Some(pal.pill_bg.into()),
        border: Border {
            width: 1.2,
            color: pal.pill_border,
            radius: 999.into(),
        },
        ..Default::default()
    })
    .into()
}

#[allow(clippy::too_many_arguments)]
fn spectacle_overlay<'a, M: Clone + 'static>(
    active: &ActiveCelebration,
    elapsed: f32,
    duration_secs: f32,
    theme: DesktopTheme,
    pal: CelebrationPalette,
    accent: Color,
    on_dismiss: M,
    on_set_off: M,
) -> Element<'a, M> {
    let kicker = if active.is_preview {
        format!("PREVIEW · {}", active.kind.kicker())
    } else {
        active.kind.kicker().to_string()
    };
    let headline = active.payload.headline.clone();
    let detail = active.payload.detail.clone();
    let badge = active.payload.badge.clone();

    if active.mode == CelebrationMode::StaticReducedMotion {
        let mut title_row = row![
            text(headline)
                .size(26)
                .font(Font {
                    weight: Weight::Black,
                    ..Font::MONOSPACE
                })
                .color(pal.card_ink),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        if !badge.is_empty() {
            title_row = title_row.push(badge_pill(badge, pal));
        }

        let card = container(
            column![
                row![
                    container(Space::new().width(8).height(8)).style(move |_| container::Style {
                        background: Some(accent.into()),
                        border: Border {
                            radius: 4.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
                    text(kicker)
                        .size(11)
                        .font(font_mono_bold())
                        .color(pal.card_muted),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                title_row,
                text(detail).size(13).color(pal.card_muted),
                row![
                    Space::new().width(Fill),
                    button(text("Turn off celebrations").size(12))
                        .padding([8, 12])
                        .style(secondary)
                        .on_press(on_set_off),
                    button(text("Dismiss (Esc)").size(12).font(font_semibold()))
                        .padding([8, 14])
                        .style(primary)
                        .on_press(on_dismiss.clone()),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(10),
        )
        .padding(20)
        .max_width(560)
        .style(move |_| container::Style {
            background: Some(pal.card_bg.into()),
            text_color: Some(pal.card_ink),
            border: Border {
                width: 1.5,
                color: accent,
                radius: 14.into(),
            },
            shadow: Shadow {
                color: pal.card_shadow,
                offset: Vector::new(0.0, 6.0),
                blur_radius: 20.0,
            },
            ..Default::default()
        });

        let scrim = mouse_area(
            container(opaque(card))
                .width(Fill)
                .height(Fill)
                .center_x(Fill)
                .center_y(Fill)
                .style(move |_| container::Style {
                    background: Some(pal.veil.into()),
                    ..Default::default()
                }),
        )
        .on_press(on_dismiss);

        return opaque(
            container(scrim)
                .width(Fill)
                .height(Fill)
                .id("celebration-overlay"),
        );
    }

    // Animated or CaptureFrozen Tier 1 spectacle: full-viewport GPU shader + opaque editorial HUD.
    let mut title_row = row![
        text(headline)
            .size(28)
            .font(Font {
                weight: Weight::Black,
                ..Font::MONOSPACE
            })
            .color(pal.card_ink),
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    if !badge.is_empty() {
        title_row = title_row.push(badge_pill(badge, pal));
    }

    let lockup = opaque(
        container(
            column![
                row![
                    container(Space::new().width(8).height(8)).style(move |_| container::Style {
                        background: Some(accent.into()),
                        border: Border {
                            radius: 4.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
                    text(kicker)
                        .size(11)
                        .font(font_mono_bold())
                        .color(pal.card_muted),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                title_row,
                text(detail).size(13).color(pal.card_muted),
            ]
            .spacing(6),
        )
        .padding([14, 18])
        .max_width(580)
        .style(move |_| container::Style {
            background: Some(pal.card_bg.into()),
            text_color: Some(pal.card_ink),
            border: Border {
                width: 1.5,
                color: accent,
                radius: 12.into(),
            },
            shadow: Shadow {
                color: pal.card_shadow,
                offset: Vector::new(0.0, 5.0),
                blur_radius: 18.0,
            },
            ..Default::default()
        }),
    );

    let dock = opaque(
        container(
            row![
                button(text("Turn off celebrations").size(12))
                    .padding([8, 12])
                    .style(secondary)
                    .on_press(on_set_off),
                button(text("Dismiss (Esc)").size(12).font(font_semibold()))
                    .padding([8, 14])
                    .style(primary)
                    .on_press(on_dismiss.clone()),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding(6)
        .style(move |_| container::Style {
            background: Some(pal.card_bg.into()),
            border: Border {
                width: 1.0,
                color: pal.card_border,
                radius: 10.into(),
            },
            shadow: Shadow {
                color: pal.card_shadow,
                offset: Vector::new(0.0, 4.0),
                blur_radius: 14.0,
            },
            ..Default::default()
        }),
    );

    let hud_layer = column![
        row![lockup, Space::new().width(Fill)].align_y(Alignment::Start),
        Space::new().height(Fill),
        row![Space::new().width(Fill), dock].align_y(Alignment::End),
    ]
    .padding(24)
    .width(Fill)
    .height(Fill);

    let gpu_backdrop = mouse_area(
        shader(CelebrationShader {
            kind: active.kind,
            theme,
            time: elapsed,
            duration: duration_secs,
            is_static: matches!(active.mode, CelebrationMode::CaptureFrozen(_)),
        })
        .width(Fill)
        .height(Fill),
    )
    .on_press(on_dismiss);

    opaque(
        container(stack![gpu_backdrop, hud_layer].width(Fill).height(Fill))
            .width(Fill)
            .height(Fill)
            .id("celebration-overlay"),
    )
}

#[allow(clippy::too_many_arguments)]
fn flourish_overlay<'a, M: Clone + 'static>(
    active: &ActiveCelebration,
    elapsed: f32,
    duration_secs: f32,
    theme: DesktopTheme,
    pal: CelebrationPalette,
    accent: Color,
    on_dismiss: M,
) -> Element<'a, M> {
    let headline = active.payload.headline.clone();
    let detail = active.payload.detail.clone();
    let badge = active.payload.badge.clone();

    let mut header = row![
        container(Space::new().width(8).height(8)).style(move |_| container::Style {
            background: Some(accent.into()),
            border: Border {
                radius: 4.into(),
                ..Default::default()
            },
            ..Default::default()
        }),
        text(headline)
            .size(13)
            .font(font_semibold())
            .color(pal.card_ink),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    if !badge.is_empty() {
        header = header.push(badge_pill(badge, pal));
    }

    let pill_body = row![
        column![header, text(detail).size(12).color(pal.card_muted)].spacing(4),
        button(text("×").size(13).font(font_semibold()))
            .padding([4, 8])
            .style(secondary)
            .on_press(on_dismiss),
    ]
    .spacing(12)
    .align_y(Alignment::Center);

    // Only the compact pill itself is opaque; the rest of the viewport stays 100% non-blocking!
    let floating_pill = opaque(container(pill_body).padding([10, 14]).max_width(440).style(
        move |_| container::Style {
            background: Some(pal.card_bg.into()),
            text_color: Some(pal.card_ink),
            border: Border {
                width: 1.5,
                color: accent,
                radius: 12.into(),
            },
            shadow: Shadow {
                color: pal.card_shadow,
                offset: Vector::new(0.0, 4.0),
                blur_radius: 16.0,
            },
            ..Default::default()
        },
    ));

    let pill_layer = column![
        Space::new().height(Fill),
        row![Space::new().width(Fill), floating_pill].align_y(Alignment::End),
    ]
    .padding(20)
    .width(Fill)
    .height(Fill);

    let render_shader = matches!(
        active.mode,
        CelebrationMode::Animated | CelebrationMode::CaptureFrozen(_)
    );

    if render_shader {
        let fx_layer = shader(CelebrationShader {
            kind: active.kind,
            theme,
            time: elapsed,
            duration: duration_secs,
            is_static: matches!(active.mode, CelebrationMode::CaptureFrozen(_)),
        })
        .width(Fill)
        .height(Fill);

        container(stack![fx_layer, pill_layer].width(Fill).height(Fill))
            .width(Fill)
            .height(Fill)
            .id("celebration-flourish")
            .into()
    } else {
        container(pill_layer)
            .width(Fill)
            .height(Fill)
            .id("celebration-flourish")
            .into()
    }
}

// ============================================================================
// WGSL Fragment Shader — 10 Hand-Crafted Procedural Milestone Scenes
// ============================================================================

const CELEBRATION_WGSL: &str = r#"
struct CelebrationUniform {
    kind: u32,
    theme_mode: u32,
    is_paper: u32,
    is_static: u32,
    time: f32,
    duration: f32,
    width: f32,
    height: f32,
    primary: vec4f,
    secondary: vec4f,
    highlight: vec4f,
    emerald: vec4f,
    plasma: vec4f,
    silhouette: vec4f,
    window_glow: vec4f,
    veil: vec4f,
}

@group(0) @binding(0) var<uniform> u: CelebrationUniform;

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}

@vertex fn vertex(@builtin(vertex_index) index: u32) -> Vertex {
    let points = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    var out: Vertex;
    out.position = vec4f(points[index], 0.0, 1.0);
    out.uv = points[index] * vec2f(0.5, -0.5) + 0.5;
    return out;
}

const PI: f32 = 3.14159265359;
const TAU: f32 = 6.28318530718;

fn sq(x: f32) -> f32 {
    return x * x;
}

fn hash11(p: f32) -> f32 {
    return fract(sin(p * 127.1 + 311.7) * 43758.5453123);
}

fn ease_out_cubic(x: f32) -> f32 {
    let u0 = 1.0 - clamp(x, 0.0, 1.0);
    return 1.0 - u0 * u0 * u0;
}

fn sd_box(p: vec2f, b: vec2f) -> f32 {
    let d = abs(p) - b;
    return length(max(d, vec2f(0.0))) + min(max(d.x, d.y), 0.0);
}

fn sd_segment(p: vec2f, a: vec2f, b: vec2f) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let denom = max(dot(ba, ba), 1e-6);
    let h = clamp(dot(pa, ba) / denom, 0.0, 1.0);
    return length(pa - ba * h);
}

// Isosceles triangle with base width 2*bw at y=0 and apex at y=-bh (screen +y is down).
fn sd_roof(p: vec2f, bw: f32, bh: f32) -> f32 {
    let q = vec2f(abs(p.x), p.y);
    let a = vec2f(0.0, -bh);
    let b = vec2f(bw, 0.0);
    let e = b - a;
    let w = q - a;
    let t = clamp(dot(w, e) / max(dot(e, e), 1e-6), 0.0, 1.0);
    let d_slope = length(w - e * t);
    let d_base = length(vec2f(max(q.x - bw, 0.0), q.y));
    let d = min(d_slope, d_base);
    let inside = (q.y <= 0.0) && (q.y >= -bh) && (q.x <= bw * (1.0 + q.y / max(bh, 1e-4)));
    return select(d, -d, inside);
}

fn sd_octagon(p: vec2f, r: f32) -> f32 {
    let k = vec3f(-0.92387953, 0.38268343, 0.41421356);
    var q = abs(p);
    q = q - 2.0 * min(dot(vec2f(k.x, k.y), q), 0.0) * vec2f(k.x, k.y);
    q = q - 2.0 * min(dot(vec2f(-k.x, k.y), q), 0.0) * vec2f(-k.x, k.y);
    q = q - vec2f(clamp(q.x, -k.z * r, k.z * r), r);
    return length(q) * sign(q.y);
}

fn blend_over(dst: vec4f, src_rgb: vec3f, src_a: f32) -> vec4f {
    let a = clamp(src_a, 0.0, 1.0);
    let premul = clamp(src_rgb, vec3f(0.0), vec3f(1.0)) * a;
    return vec4f(premul + dst.rgb * (1.0 - a), a + dst.a * (1.0 - a));
}

fn blend_add(dst: vec4f, glow_rgb: vec3f, strength: f32) -> vec4f {
    let s = clamp(strength, 0.0, 1.0);
    if (s <= 0.0005) {
        return dst;
    }
    if (u.is_paper != 0u) {
        return blend_over(dst, glow_rgb, s * 0.88);
    }
    let add_rgb = clamp(glow_rgb, vec3f(0.0), vec3f(1.0)) * s;
    return vec4f(
        clamp(dst.rgb + add_rgb, vec3f(0.0), vec3f(1.0)),
        clamp(max(dst.a, s * 0.92), 0.0, 1.0),
    );
}

fn envelope(t: f32, dur: f32) -> f32 {
    let fade_in = smoothstep(0.0, min(0.22, dur * 0.14), t);
    let fade_out = 1.0 - smoothstep(max(dur - 0.38, dur * 0.72), dur, t);
    return clamp(fade_in * fade_out, 0.0, 1.0);
}

// ============================================================================
// 0: Thatched-Roof Cottages (Tier 1, 3.8s)
// ============================================================================
fn render_cottages(uv: vec2f, aspect: f32, t: f32, dur: f32) -> vec4f {
    let env = envelope(t, dur);
    let aa = 2.0 / max(min(u.width, u.height), 1.0);
    var out = blend_over(vec4f(0.0), u.veil.rgb, u.veil.a * env);

    // Sweeping dragon fireball trajectory left-to-right across the skyline.
    let sweep = ease_out_cubic(clamp((t - 0.25) / 2.35, 0.0, 1.0));
    let fb_x = mix(-0.10, 1.14, sweep);
    let fb_y = 0.67 - 0.14 * sin(sweep * PI) + 0.016 * sin(t * 9.0);
    let horizon_glow = exp(-sq(max((uv.y - 0.90) * 3.4, 0.0))) * smoothstep(0.15, 0.85, sweep) * 0.36 * env;
    out = blend_add(out, mix(u.primary.rgb, u.secondary.rgb, 0.45), horizon_glow);

    // Rolling dark hillside floor along the bottom 8%.
    let hill_y = 0.935 + 0.012 * sin(uv.x * 9.0 + 0.4) + 0.007 * cos(uv.x * 17.0);
    let hill_mask = smoothstep(hill_y - aa, hill_y + aa, uv.y);
    out = blend_over(out, u.silhouette.rgb * 0.85, hill_mask * env);

    // 8 silhouetted medieval thatched-roof cottages with pitched roofs, chimneys & windows.
    for (var i = 0u; i < 8u; i = i + 1u) {
        let fi = f32(i);
        let cx = 0.085 + fi * 0.118 + (hash11(fi * 3.1) - 0.5) * 0.022;
        let base_y = 0.945;
        let body_w = 0.036 + hash11(fi * 7.3) * 0.014;
        let body_h = 0.068 + hash11(fi * 5.7) * 0.034;
        let roof_w = body_w * 1.24;
        let roof_h = 0.056 + hash11(fi * 11.1) * 0.026;
        let eave_y = base_y - body_h;

        let ignite = smoothstep(cx - 0.05, cx + 0.09, fb_x);
        let burn_age = max(fb_x - cx, 0.0);

        // Chimney on alternating sides.
        let chim_side = select(-1.0, 1.0, (i % 2u) == 0u);
        let chim_p = uv - vec2f(cx + chim_side * body_w * 0.58, eave_y - roof_h * 0.56);
        let d_chim = sd_box(chim_p, vec2f(0.0085, 0.024));
        let chim_m = 1.0 - smoothstep(-aa, aa, d_chim);

        // Cottage body.
        let body_p = uv - vec2f(cx, base_y - body_h * 0.5);
        let d_body = sd_box(body_p, vec2f(body_w, body_h * 0.5));
        let body_m = 1.0 - smoothstep(-aa, aa, d_body);

        // Pitched thatched roof with slight rustic ridge texture.
        let thatch_notch = 0.0022 * sin((uv.x - cx) * 260.0);
        let roof_p = vec2f(uv.x - cx, uv.y - eave_y + thatch_notch);
        let d_roof = sd_roof(roof_p, roof_w, roof_h);
        let roof_m = 1.0 - smoothstep(-aa, aa, d_roof);

        let sil_m = clamp(max(max(body_m, roof_m), chim_m), 0.0, 1.0);
        if (sil_m > 0.001) {
            var col = u.silhouette.rgb;
            // Roof transitions dark -> glowing orange -> incandescent gold cinder rim on ignition.
            let rim = (1.0 - smoothstep(0.0, 0.012, abs(d_roof))) * ignite;
            let roof_char = roof_m * ignite * (0.28 + 0.52 * smoothstep(0.0, 0.25, burn_age));
            col = mix(col, u.primary.rgb, roof_char * 0.65);
            col = mix(col, u.secondary.rgb, rim * 0.85);
            out = blend_over(out, col, sil_m * env);

            // Warm lit cottage windows that flicker brightly as fire approaches.
            let win_y = base_y - body_h * 0.48;
            let win_dx = body_w * 0.42;
            let w1 = sd_box(uv - vec2f(cx - win_dx, win_y), vec2f(0.0065, 0.0095));
            let w2 = sd_box(uv - vec2f(cx + win_dx, win_y), vec2f(0.0065, 0.0095));
            let win_m = 1.0 - smoothstep(-aa * 0.6, aa * 0.6, min(w1, w2));
            let flicker = 0.78 + 0.22 * sin(t * 16.0 + fi * 2.3);
            let win_col = mix(u.window_glow.rgb, u.highlight.rgb, ignite * 0.55);
            out = blend_over(out, win_col, win_m * flicker * body_m * env);
        }

        // Animated rising curved flame tongues on ignited roofs.
        if (ignite > 0.02) {
            for (var f = 0u; f < 3u; f = f + 1u) {
                let ff = f32(f);
                let fx = cx + (ff - 1.0) * roof_w * 0.44;
                let fy = eave_y - roof_h * (0.55 - abs(ff - 1.0) * 0.24);
                let flame_h = (0.055 + 0.032 * hash11(fi * 13.0 + ff * 4.7)) * ignite;
                let local_y = fy - uv.y;
                if (local_y > -0.01 && local_y < flame_h * 1.45) {
                    let ny = clamp(local_y / max(flame_h, 0.01), 0.0, 1.2);
                    let sway = sin(t * 11.0 + fi * 2.1 + ff * 3.0 + ny * 5.0) * 0.012 * ny;
                    let half_w = 0.017 * (1.0 - ny * 0.72) * ignite;
                    let dx = abs((uv.x - fx) - sway);
                    let tongue = exp(-sq(dx / max(half_w, 0.003))) * (1.0 - smoothstep(0.65, 1.18, ny)) * smoothstep(-0.008, 0.014, local_y);
                    let fcol = mix(u.primary.rgb, mix(u.secondary.rgb, u.highlight.rgb, 0.6), 1.0 - ny * 0.85);
                    out = blend_add(out, fcol, tongue * 0.78 * env);
                }
            }
        }
    }

    // Glowing dragon fireball + tapered fiery tail sweeping across the skyline.
    for (var s = 0u; s < 10u; s = s + 1u) {
        let fs = f32(s) / 9.0;
        let st = clamp(sweep - fs * 0.14, 0.0, 1.0);
        let sx = mix(-0.10, 1.14, st);
        let sy = 0.67 - 0.14 * sin(st * PI) + 0.016 * sin((t - fs * 0.22) * 9.0);
        let dp = vec2f((uv.x - sx) * aspect, uv.y - sy);
        let dist = length(dp);
        let rad = mix(0.038, 0.010, fs);
        let glow = exp(-sq(dist / max(rad, 0.004))) * (1.0 - fs * 0.72);
        let col = mix(u.highlight.rgb, mix(u.secondary.rgb, u.primary.rgb, fs), clamp(fs * 1.15, 0.0, 1.0));
        out = blend_add(out, col, glow * 0.92 * env);
    }
    // Bright fireball head core.
    let head_d = length(vec2f((uv.x - fb_x) * aspect, uv.y - fb_y));
    let head_core = exp(-sq(head_d / 0.020));
    out = blend_add(out, u.highlight.rgb, head_core * env);

    // 26 rising ember sparks + drifting ash motes from ignited cottages.
    for (var p = 0u; p < 26u; p = p + 1u) {
        let fp = f32(p);
        let seed = hash11(fp * 19.37);
        let sx0 = 0.06 + seed * 0.88;
        let lit = smoothstep(sx0 - 0.04, sx0 + 0.10, fb_x);
        if (lit > 0.05) {
            let speed = 0.14 + hash11(fp * 7.13) * 0.22;
            let age = fract(t * speed + hash11(fp * 23.1));
            let px = sx0 + sin(t * 3.2 + fp * 1.9) * 0.032 * age - 0.025 * age;
            let py = 0.86 - age * 0.56;
            let d = length(vec2f((uv.x - px) * aspect, uv.y - py));
            let is_ash = (p % 4u) == 0u;
            let life = sin(age * PI) * lit * env;
            if (is_ash) {
                let flake = 1.0 - smoothstep(0.003, 0.0055, d);
                out = blend_over(out, u.silhouette.rgb * 1.35, flake * life * 0.82);
            } else {
                let twinkle = 0.55 + 0.45 * sin(t * 14.0 + fp * 4.3);
                let spark = exp(-sq(d / 0.0055)) * life * twinkle;
                let scol = mix(u.primary.rgb, u.secondary.rgb, hash11(fp * 11.7));
                out = blend_add(out, scol, spark * 0.95);
            }
        }
    }

    return out;
}

// ============================================================================
// 1: Personal Best · Consummate V's (Tier 1, 2.8s)
// ============================================================================
fn render_personal_best(uv: vec2f, aspect: f32, t: f32, dur: f32) -> vec4f {
    let env = envelope(t, dur);
    let p = vec2f((uv.x - 0.5) * aspect, uv.y - 0.54);
    let r = length(p);
    let norm_t = clamp(t / max(dur, 0.1), 0.0, 1.0);
    var out = blend_over(vec4f(0.0), u.veil.rgb, u.veil.a * env);

    // Warm molten radial core.
    let core_glow = exp(-r * r * 14.0) * (1.0 - norm_t * 0.45) * env;
    out = blend_add(out, mix(u.primary.rgb, u.secondary.rgb, 0.55), core_glow * 0.65);

    // Twin expanding concentric molten shockwave rings.
    for (var k = 0u; k < 2u; k = k + 1u) {
        let fk = f32(k);
        let prog = ease_out_cubic(clamp((t - fk * 0.24) / 1.85, 0.0, 1.0));
        let ring_r = 0.06 + prog * 0.56;
        let ring_d = abs(r - ring_r);
        let fade = (1.0 - prog * 0.82) * smoothstep(0.0, 0.08, prog) * env;
        let core_ring = exp(-sq(ring_d / 0.009));
        let bloom_ring = exp(-sq(ring_d / 0.036)) * 0.45;
        let col = mix(u.highlight.rgb, u.primary.rgb, clamp(ring_d * 42.0, 0.0, 1.0));
        out = blend_add(out, col, (core_ring + bloom_ring) * fade);
    }

    // 6 jagged crackling "Consummate V's" ember lightning strokes radiating outward.
    let bolt_env = smoothstep(0.08, 0.26, t) * (1.0 - smoothstep(dur * 0.58, dur * 0.94, t));
    let bolt_reach = 0.08 + ease_out_cubic(clamp((t - 0.08) / 0.85, 0.0, 1.0)) * 0.44;
    for (var b = 0u; b < 6u; b = b + 1u) {
        let fb = f32(b);
        let base_ang = fb * (TAU / 6.0) - PI * 0.5 + 0.16 * sin(fb * 2.1);
        let dir = vec2f(cos(base_ang), sin(base_ang));
        let perp = vec2f(-dir.y, dir.x);
        var prev = dir * 0.045;
        for (var seg = 1u; seg <= 6u; seg = seg + 1u) {
            let fs = f32(seg) / 6.0;
            // Crisp alternating Consummate V teeth perpendicular to the ray!
            let tooth_sign = select(-1.0, 1.0, (seg % 2u) == 0u);
            let jitter = 0.82 + 0.18 * sin(t * 28.0 + fb * 3.7 + f32(seg) * 5.1);
            let amp = 0.044 * tooth_sign * jitter * (1.0 - fs * 0.25);
            let next = dir * (0.045 + bolt_reach * fs) + perp * amp;
            let d = sd_segment(p, prev, next);
            let core = exp(-sq(d / 0.0045));
            let halo = exp(-sq(d / 0.018)) * 0.52;
            let col = mix(u.highlight.rgb, u.secondary.rgb, clamp(d * 80.0, 0.0, 1.0));
            out = blend_add(out, col, (core + halo) * bolt_env * env);
            prev = next;
        }
    }

    // Central golden Consummate-V crown emblem.
    let cp = p - vec2f(0.0, -0.01);
    let d_v1 = sd_segment(cp, vec2f(-0.075, -0.042), vec2f(-0.032, 0.046));
    let d_v2 = sd_segment(cp, vec2f(-0.032, 0.046), vec2f(0.0, -0.026));
    let d_v3 = sd_segment(cp, vec2f(0.0, -0.026), vec2f(0.032, 0.046));
    let d_v4 = sd_segment(cp, vec2f(0.032, 0.046), vec2f(0.075, -0.042));
    let d_crown = min(min(d_v1, d_v2), min(d_v3, d_v4));
    let crown_pop = ease_out_cubic(clamp(t / 0.42, 0.0, 1.0)) * env;
    let crown_core = exp(-sq(d_crown / 0.006));
    let crown_halo = exp(-sq(d_crown / 0.022)) * 0.55;
    out = blend_add(out, mix(u.highlight.rgb, u.secondary.rgb, 0.45), (crown_core + crown_halo) * crown_pop);

    // 22 directional flying spark streaks.
    for (var s = 0u; s < 22u; s = s + 1u) {
        let fs = f32(s);
        let ang = hash11(fs * 9.7) * TAU;
        let spd = 0.24 + hash11(fs * 17.3) * 0.36;
        let age = clamp((t - hash11(fs * 3.9) * 0.35) / 1.4, 0.0, 1.0);
        if (age > 0.01 && age < 0.99) {
            let dir = vec2f(cos(ang), sin(ang));
            let head = dir * (0.05 + ease_out_cubic(age) * spd);
            let tail = head - dir * (0.036 * (1.0 - age * 0.5));
            let d = sd_segment(p, tail, head);
            let streak = exp(-sq(d / 0.004)) * (1.0 - age) * env;
            let col = mix(u.highlight.rgb, u.primary.rgb, age);
            out = blend_add(out, col, streak * 0.95);
        }
    }

    return out;
}

// ============================================================================
// 2: Plasma Overdrive 5M+ (Tier 1, 4.2s)
// ============================================================================
fn render_plasma(uv: vec2f, aspect: f32, t: f32, dur: f32) -> vec4f {
    let env = envelope(t, dur);
    let p = vec2f((uv.x - 0.5) * aspect, uv.y - 0.54);
    let r = length(p);
    let ang = select(atan2(p.y, p.x), 0.0, r < 1e-5);
    var out = blend_over(vec4f(0.0), u.veil.rgb, u.veil.a * env);

    let white_hot = vec3f(0.96, 0.99, 1.0);
    let cyan_core = mix(u.plasma.rgb, vec3f(0.42, 0.92, 1.0), 0.55);
    let violet_rim = mix(u.primary.rgb, vec3f(0.46, 0.36, 1.0), 0.65);

    // Planckian white-blue plasma core burst.
    let pulse = 0.88 + 0.12 * sin(t * 14.0);
    let core_in = exp(-r * r * 42.0) * pulse;
    let core_mid = exp(-r * r * 11.0) * 0.78;
    let core_far = exp(-r * r * 3.4) * 0.38;
    out = blend_add(out, violet_rim, core_far * env);
    out = blend_add(out, cyan_core, core_mid * env);
    out = blend_add(out, white_hot, core_in * env);

    // Twin staggered expanding Planckian plasma shockwaves.
    for (var k = 0u; k < 2u; k = k + 1u) {
        let fk = f32(k);
        let ring_active = step(fk * 0.85, t);
        let cycle = fract(max(t - fk * 0.85, 0.0) / 2.2);
        let rr = 0.05 + ease_out_cubic(cycle) * 0.68;
        let dr = abs(r - rr);
        let fade = (1.0 - cycle) * smoothstep(0.0, 0.09, cycle) * ring_active * env;
        let ring_hot = exp(-sq(dr / 0.0085));
        let ring_cyan = exp(-sq(dr / 0.028)) * 0.62;
        let ring_vio = exp(-sq((r - (rr + 0.022)) / 0.030)) * 0.45;
        out = blend_add(out, violet_rim, ring_vio * fade);
        out = blend_add(out, cyan_core, ring_cyan * fade);
        out = blend_add(out, white_hot, ring_hot * fade);
    }

    // 10 radial harmonic plasma filaments arcing outward.
    let fil_wave = abs(sin(ang * 5.0 + t * 2.4 + sin(r * 14.0 - t * 6.0) * 0.65));
    let fil_sharp = exp(-sq(fil_wave / 0.14)) * smoothstep(0.03, 0.12, r) * exp(-r * 2.8);
    out = blend_add(out, mix(cyan_core, violet_rim, clamp(r * 1.8, 0.0, 1.0)), fil_sharp * 0.68 * env);

    // 32 high-velocity twinkling cyan-white-violet micro-sparks.
    for (var s = 0u; s < 32u; s = s + 1u) {
        let fs = f32(s);
        let sa = hash11(fs * 13.7) * TAU + t * (0.28 + hash11(fs * 5.3) * 0.25);
        let age = fract(t * (0.42 + hash11(fs * 8.1) * 0.45) + hash11(fs * 29.7));
        let rad = 0.05 + ease_out_cubic(age) * (0.48 + hash11(fs * 4.1) * 0.26);
        let sp = vec2f(cos(sa), sin(sa)) * rad;
        let tail = vec2f(cos(sa), sin(sa)) * max(rad - 0.028, 0.02);
        let d = sd_segment(p, tail, sp);
        let twinkle = 0.55 + 0.45 * sin(t * 22.0 + fs * 3.7);
        let life = sin(age * PI) * twinkle * env;
        let spark = exp(-sq(d / 0.0042)) * life;
        let col = select(select(cyan_core, violet_rim, (s % 3u) == 1u), white_hot, (s % 3u) == 0u);
        out = blend_add(out, col, spark * 0.96);
    }

    return out;
}

// ============================================================================
// 3: Phoenix Rebirth (Tier 1, 3.0s)
// ============================================================================
fn render_phoenix(uv: vec2f, aspect: f32, t: f32, dur: f32) -> vec4f {
    let env = envelope(t, dur);
    let norm_t = clamp(t / max(dur, 0.1), 0.0, 1.0);
    let p = vec2f((uv.x - 0.5) * aspect, uv.y - 0.54);
    let r = length(p);
    var out = blend_over(vec4f(0.0), u.veil.rgb, u.veil.a * env);

    // Luminous rising transformation band sweeping upward across the viewport.
    let trans_y = mix(0.86, 0.34, ease_out_cubic(clamp(t / 1.9, 0.0, 1.0)));
    let band_d = abs(uv.y - trans_y);
    let band_glow = exp(-sq(band_d / 0.045)) * (1.0 - norm_t * 0.45) * env;
    out = blend_add(out, mix(u.emerald.rgb, u.plasma.rgb, 0.35), band_glow * 0.34);

    // 30 rising particles: dark charred ash below trans_y -> flashes & inverts into emerald/cyan rebirth sparks!
    for (var i = 0u; i < 30u; i = i + 1u) {
        let fi = f32(i);
        let sx = 0.14 + hash11(fi * 17.1) * 0.72;
        let spd = 0.28 + hash11(fi * 9.3) * 0.24;
        let age = fract(t * spd + hash11(fi * 23.7));
        let px = sx + sin(t * 2.8 + fi * 2.4) * 0.028;
        let py = 0.94 - age * 0.78;
        let d = length(vec2f((uv.x - px) * aspect, uv.y - py));
        let life = sin(age * PI) * env;
        let reborn = 1.0 - smoothstep(trans_y - 0.04, trans_y + 0.04, py);
        if (reborn < 0.5) {
            let ash_m = (1.0 - smoothstep(0.004, 0.007, d)) * (1.0 - reborn * 1.5);
            out = blend_over(out, u.silhouette.rgb * 1.25, ash_m * life * 0.85);
        }
        if (reborn > 0.05) {
            let flash = exp(-sq((py - trans_y) / 0.035));
            let spark = exp(-sq(d / 0.0068)) * reborn * life;
            let scol = mix(mix(u.emerald.rgb, u.plasma.rgb, hash11(fi * 5.9)), u.highlight.rgb, flash * 0.75);
            out = blend_add(out, scol, spark * 0.95);
        }
    }

    // Precision 0% -> 100% rebirth ring snapping shut with radial emerald glow pulse.
    let ring_r = 0.205;
    let ring_d = abs(r - ring_r);
    let sweep_prog = ease_out_cubic(clamp((t - 0.18) / 1.65, 0.0, 1.0));
    // Track outline.
    let track = exp(-sq(ring_d / 0.0045)) * 0.28 * env;
    out = blend_add(out, u.emerald.rgb, track);

    // Clockwise sweep angle from 12 o'clock; smoothly seal at 100% without a 12-o'clock wrap notch.
    var ang = select(atan2(p.x, -p.y), 0.0, r < 1e-5);
    if (ang < 0.0) {
        ang = ang + TAU;
    }
    let frac = ang / TAU;
    let closed = smoothstep(0.96, 0.998, sweep_prog);
    let arc_aa = 0.004;
    let sweep_mask = max(1.0 - smoothstep(sweep_prog - arc_aa, sweep_prog + arc_aa, frac), closed)
        * smoothstep(0.0, 0.015, sweep_prog);
    let arc_core = exp(-sq(ring_d / 0.0075)) * sweep_mask;
    let arc_halo = exp(-sq(ring_d / 0.026)) * sweep_mask * 0.52;
    let arc_col = mix(u.emerald.rgb, u.plasma.rgb, (0.5 - 0.5 * cos(ang)) * 0.45);
    out = blend_add(out, arc_col, (arc_core + arc_halo) * env);

    // Leading bright comet tip on the ring.
    if (sweep_prog > 0.01 && sweep_prog < 0.995) {
        let tip_a = sweep_prog * TAU;
        let tip = vec2f(sin(tip_a), -cos(tip_a)) * ring_r;
        let td = length(p - tip);
        let tip_glow = exp(-sq(td / 0.018));
        out = blend_add(out, u.highlight.rgb, tip_glow * env);
    }

    // Lock-in snap pulse once ring reaches 100%.
    let snap_t = clamp((t - 1.75) / 0.95, 0.0, 1.0);
    if (snap_t > 0.0) {
        let snap_r = ring_r + ease_out_cubic(snap_t) * 0.24;
        let snap_d = abs(r - snap_r);
        let snap_glow = exp(-sq(snap_d / 0.016)) * (1.0 - snap_t) * env;
        out = blend_add(out, mix(u.highlight.rgb, u.emerald.rgb, 0.5), snap_glow * 0.95);
    }

    return out;
}

// ============================================================================
// 4: Ignition Relay (Tier 2, 1.8s — Non-Blocking)
// ============================================================================
fn render_relay(uv: vec2f, aspect: f32, t: f32, dur: f32) -> vec4f {
    let env = envelope(t, dur);
    let norm_t = clamp(t / max(dur, 0.1), 0.0, 1.0);
    var out = vec4f(0.0);

    let a_pt = vec2f(0.14, 0.80);
    let ctrl = vec2f(0.50, 0.52);
    let b_pt = vec2f(0.86, 0.80);

    let flight = ease_out_cubic(clamp(norm_t / 0.66, 0.0, 1.0));

    // Faint parabolic guide trajectory + glowing 14-segment tapered ember comet tail.
    for (var s = 0u; s < 14u; s = s + 1u) {
        let fs = f32(s) / 13.0;
        let u0 = clamp(flight - fs * 0.26, 0.0, 1.0);
        let inv = 1.0 - u0;
        let pt = inv * inv * a_pt + 2.0 * inv * u0 * ctrl + u0 * u0 * b_pt;
        let d = length(vec2f((uv.x - pt.x) * aspect, uv.y - pt.y));
        let rad = mix(0.018, 0.0045, fs);
        let glow = exp(-sq(d / rad)) * (1.0 - fs * 0.78) * smoothstep(0.0, 0.06, flight);
        let col = mix(u.highlight.rgb, mix(u.secondary.rgb, u.primary.rgb, fs), clamp(fs * 1.1, 0.0, 1.0));
        out = blend_add(out, col, glow * 0.95 * env);
    }

    // Origin node A (warm launch pulse).
    let d_a = length(vec2f((uv.x - a_pt.x) * aspect, uv.y - a_pt.y));
    let launch_pulse = (1.0 - smoothstep(0.15, 0.70, norm_t)) * env;
    let a_ring = exp(-sq(abs(d_a - (0.018 + flight * 0.045)) / 0.005)) * launch_pulse;
    let a_dot = exp(-sq(d_a / 0.014)) * env * 0.85;
    out = blend_add(out, u.primary.rgb, (a_dot + a_ring) * 0.9);

    // Destination node B (emerald landing spark ring + 10-ray burst).
    let land_t = clamp((norm_t - 0.56) / 0.44, 0.0, 1.0);
    let bp = vec2f((uv.x - b_pt.x) * aspect, uv.y - b_pt.y);
    let d_b = length(bp);
    let b_dot = exp(-sq(d_b / 0.016)) * (0.35 + 0.65 * smoothstep(0.0, 0.2, land_t)) * env;
    out = blend_add(out, u.emerald.rgb, b_dot);
    if (land_t > 0.01) {
        let burst_r = 0.018 + ease_out_cubic(land_t) * 0.095;
        let burst_ring = exp(-sq(abs(d_b - burst_r) / 0.006)) * (1.0 - land_t) * env;
        out = blend_add(out, mix(u.highlight.rgb, u.emerald.rgb, 0.5), burst_ring);
        for (var r_idx = 0u; r_idx < 10u; r_idx = r_idx + 1u) {
            let ang = f32(r_idx) * (TAU / 10.0) + 0.2;
            let dir = vec2f(cos(ang), sin(ang));
            let p0 = dir * (0.015 + ease_out_cubic(land_t) * 0.035);
            let p1 = dir * (0.028 + ease_out_cubic(land_t) * 0.088);
            let sd = sd_segment(bp, p0, p1);
            let ray = exp(-sq(sd / 0.0038)) * (1.0 - land_t) * env;
            out = blend_add(out, mix(u.highlight.rgb, u.emerald.rgb, 0.45), ray);
        }
    }

    return out;
}

// ============================================================================
// 5: Runway Ignition Wave (Tier 2, 1.6s — Non-Blocking)
// ============================================================================
fn render_runway(uv: vec2f, aspect: f32, t: f32, dur: f32) -> vec4f {
    let env = envelope(t, dur);
    let wave_x = ease_out_cubic(clamp(t / (dur * 0.72), 0.0, 1.0));
    var out = vec4f(0.0);

    // Subtle top perimeter flare line & bottom luminous runway rail.
    let top_bar = exp(-sq((uv.y - 0.014) / 0.0045)) * step(uv.x, 0.06 + wave_x * 0.88) * 0.65 * env;
    let bot_bar = exp(-sq((uv.y - 0.945) / 0.0048)) * smoothstep(0.04, 0.08, uv.x) * (1.0 - smoothstep(0.08 + wave_x * 0.86, 0.14 + wave_x * 0.86, uv.x)) * 0.78 * env;
    out = blend_add(out, u.emerald.rgb, top_bar + bot_bar);

    // 8 staggered left-to-right architectural runway beacon nodes locking green.
    for (var i = 0u; i < 8u; i = i + 1u) {
        let fi = f32(i);
        let nx = 0.08 + fi * 0.12;
        let ny = 0.945;
        let start = fi * 0.065;
        let lit = clamp((t - start) / 0.42, 0.0, 1.0);
        if (lit > 0.01) {
            let dp = vec2f((uv.x - nx) * aspect, uv.y - ny);
            let d = length(dp);
            let pop = ease_out_cubic(lit);
            let node_col = mix(u.secondary.rgb, u.emerald.rgb, smoothstep(0.18, 0.65, lit));
            let core = exp(-sq(d / 0.010)) * env;
            let halo_r = 0.010 + pop * 0.046;
            let halo = exp(-sq(abs(d - halo_r) / 0.0042)) * (1.0 - pop) * env;
            out = blend_add(out, mix(u.highlight.rgb, node_col, 0.5), (core + halo) * 0.95);
        }
    }

    return out;
}

// ============================================================================
// 6: Forge Glint (Tier 2, 1.5s — Non-Blocking)
// ============================================================================
fn render_forge_glint(uv: vec2f, aspect: f32, t: f32, dur: f32) -> vec4f {
    let env = envelope(t, dur);
    let norm_t = clamp(t / max(dur, 0.1), 0.0, 1.0);
    let center = vec2f(0.84, 0.73);
    let p = vec2f((uv.x - center.x) * aspect, uv.y - center.y);
    let aa = 2.0 / max(min(u.width, u.height), 1.0);
    var out = vec4f(0.0);

    // Forged octagonal metallic coin/emblem with bevel rim.
    let rad = 0.072 * (0.85 + 0.15 * ease_out_cubic(clamp(norm_t * 3.0, 0.0, 1.0)));
    let d_oct = sd_octagon(p, rad);
    let oct_fill = 1.0 - smoothstep(-aa, aa, d_oct);
    let oct_rim = 1.0 - smoothstep(0.0, 0.008, abs(d_oct));

    if (oct_fill > 0.001) {
        let base = mix(u.silhouette.rgb * 1.45, u.secondary.rgb * 0.55, 0.32 + 0.25 * (p.y / max(rad, 0.01)));
        out = blend_over(out, base, oct_fill * 0.92 * env);

        // Diagonal specular metallic sheen sweeping -45 deg across the emblem face.
        let sheen_pos = mix(-0.14, 0.14, ease_out_cubic(clamp((norm_t - 0.08) / 0.58, 0.0, 1.0)));
        let diag = (p.x + p.y) * 0.70710678 - sheen_pos;
        let sheen = exp(-sq(diag / 0.018)) * oct_fill;
        out = blend_add(out, u.highlight.rgb, sheen * 0.95 * env);
    }
    out = blend_add(out, mix(u.secondary.rgb, u.highlight.rgb, 0.45), oct_rim * 0.92 * env);

    // 8-point forge-hammer starburst at peak sheen.
    let burst = sin(clamp((norm_t - 0.20) / 0.62, 0.0, 1.0) * PI);
    if (burst > 0.01) {
        let bp = p - vec2f(0.018, -0.018);
        for (var k = 0u; k < 8u; k = k + 1u) {
            let ang = f32(k) * (PI * 0.25);
            let dir = vec2f(cos(ang), sin(ang));
            let len = select(0.078, 0.125, (k % 2u) == 0u) * burst;
            let d = sd_segment(bp, vec2f(0.0), dir * len);
            let ray = exp(-sq(d / 0.0036)) * burst;
            out = blend_add(out, mix(u.highlight.rgb, u.secondary.rgb, 0.35), ray * env);
        }
    }

    return out;
}

// ============================================================================
// 7: Streak Hearth Upgrade (Tier 2, 2.2s — Non-Blocking)
// ============================================================================
fn render_streak(uv: vec2f, aspect: f32, t: f32, dur: f32) -> vec4f {
    let env = envelope(t, dur);
    let norm_t = clamp(t / max(dur, 0.1), 0.0, 1.0);
    let center = vec2f(0.50, 0.78);
    let p = vec2f((uv.x - center.x) * aspect, uv.y - center.y);
    var out = vec4f(0.0);

    // Twin symmetrical Dragon-Breath flame plumes curving upward on left and right flanks.
    for (var side = 0u; side < 2u; side = side + 1u) {
        let sgn = select(-1.0, 1.0, side == 1u);
        for (var seg = 0u; seg < 10u; seg = seg + 1u) {
            let fs = f32(seg) / 9.0;
            let sway = sin(t * 9.0 + fs * 4.5 + f32(side) * PI) * 0.010 * fs;
            let pt = vec2f(
                sgn * (0.042 + 0.045 * sin(fs * PI * 0.85)) + sway,
                0.04 - fs * 0.17,
            );
            let d = length(p - pt);
            let rad = mix(0.024, 0.008, fs) * (0.85 + 0.15 * sin(t * 12.0 + fs * 5.0));
            let plume = exp(-sq(d / rad)) * (1.0 - fs * 0.35);
            let col = mix(u.highlight.rgb, mix(u.secondary.rgb, u.primary.rgb, fs), clamp(fs * 1.15, 0.0, 1.0));
            out = blend_add(out, col, plume * 0.88 * env);
        }
    }

    // Geometric forged hearth diamond crest at center.
    let crest_d = abs(abs(p.x) + abs(p.y + 0.01) - 0.058);
    let crest = exp(-sq(crest_d / 0.0055));
    let crest_halo = exp(-sq(crest_d / 0.020)) * 0.45;
    out = blend_add(out, mix(u.highlight.rgb, u.secondary.rgb, 0.45), (crest + crest_halo) * env);

    // 16 ascending golden spiral sparks.
    for (var i = 0u; i < 16u; i = i + 1u) {
        let fi = f32(i);
        let age = fract(norm_t * 1.35 + hash11(fi * 13.3));
        let ang = age * 5.5 + fi * 1.7;
        let spiral_r = 0.03 + 0.065 * (1.0 - age * 0.35);
        let sp = vec2f(cos(ang) * spiral_r, 0.05 - age * 0.25);
        let d = length(p - sp);
        let spark = exp(-sq(d / 0.0052)) * sin(age * PI) * env;
        out = blend_add(out, mix(u.secondary.rgb, u.highlight.rgb, 0.5), spark * 0.95);
    }

    return out;
}

// ============================================================================
// 8: Thermal Convection (Tier 3, 2.0s — Non-Blocking)
// ============================================================================
fn render_convection(uv: vec2f, aspect: f32, t: f32, dur: f32) -> vec4f {
    let env = envelope(t, dur);
    var out = vec4f(0.0);

    // 4 layered undulating translucent thermal convection shimmer ribbons along lower band.
    for (var w = 0u; w < 4u; w = w + 1u) {
        let fw = f32(w);
        let rise = fract(t * (0.28 + fw * 0.06) + fw * 0.25);
        let base_y = 0.98 - rise * 0.34;
        let wave_y = base_y + 0.016 * sin(uv.x * (10.0 + fw * 3.0) + t * 4.2 + fw * 1.7);
        let d = abs(uv.y - wave_y);
        let ribbon = exp(-sq(d / 0.016)) * sin(rise * PI) * 0.36 * env;
        let col = mix(u.primary.rgb, u.secondary.rgb, rise);
        out = blend_add(out, col, ribbon);
    }

    // 24 buoyant upward-drifting thermal spark motes.
    for (var i = 0u; i < 24u; i = i + 1u) {
        let fi = f32(i);
        let x0 = 0.08 + hash11(fi * 17.7) * 0.84;
        let age = fract(t * (0.36 + hash11(fi * 8.3) * 0.30) + hash11(fi * 31.1));
        let px = x0 + sin(t * 4.5 + fi * 2.1 + age * 5.0) * 0.022;
        let py = 0.98 - age * 0.42;
        let d = length(vec2f((uv.x - px) * aspect, uv.y - py));
        let life = sin(age * PI) * env;
        let mote = exp(-sq(d / 0.0062)) * life;
        let col = mix(u.primary.rgb, mix(u.secondary.rgb, u.highlight.rgb, 0.55), age);
        out = blend_add(out, col, mote * 0.92);
    }

    return out;
}

// ============================================================================
// 9: Forge Cooldown Steam (Tier 2/3, 1.6s — Non-Blocking)
// ============================================================================
fn render_cooldown_steam(uv: vec2f, aspect: f32, t: f32, dur: f32) -> vec4f {
    let env = envelope(t, dur);
    let norm_t = clamp(t / max(dur, 0.1), 0.0, 1.0);
    let origin = vec2f(0.84, 0.78);
    let p = vec2f((uv.x - origin.x) * aspect, uv.y - origin.y);
    var out = vec4f(0.0);

    // Indicator ring transitioning smoothly from warm amber to cool emerald ready state.
    let cool = smoothstep(0.15, 0.72, norm_t);
    let ring_col = mix(u.secondary.rgb, u.emerald.rgb, cool);
    let r = length(p);
    let ring = exp(-sq(abs(r - 0.044) / 0.0055));
    let halo = exp(-sq(abs(r - 0.044) / 0.020)) * 0.42;
    out = blend_add(out, ring_col, (ring + halo) * env);

    // 5 soft curling translucent steam wisps rising upward and dissipating cleanly.
    let steam_col = mix(u.highlight.rgb, u.emerald.rgb, 0.28);
    for (var s = 0u; s < 5u; s = s + 1u) {
        let fs = f32(s);
        let x_off = (fs - 2.0) * 0.024;
        let local_rise = origin.y - uv.y;
        if (local_rise > -0.01 && local_rise < 0.28) {
            let ny = clamp(local_rise / 0.25, 0.0, 1.0);
            let curl = sin(ny * 7.5 - t * 5.2 + fs * 1.9) * (0.014 + ny * 0.026);
            let dx = abs(((uv.x - origin.x) * aspect) - (x_off + curl));
            let width = 0.010 + ny * 0.022;
            let wisp = exp(-sq(dx / width)) * smoothstep(0.0, 0.14, ny) * (1.0 - smoothstep(0.55, 1.0, ny));
            let drift_fade = smoothstep(0.0, 0.25, norm_t + fs * 0.04) * (1.0 - norm_t * 0.25);
            out = blend_over(out, steam_col, wisp * 0.34 * drift_fade * env);
        }
    }

    return out;
}

@fragment fn fragment(in: Vertex) -> @location(0) vec4f {
    let aspect = max(u.width, 1.0) / max(u.height, 1.0);
    let t = clamp(u.time, 0.0, max(u.duration, 0.05));
    let dur = max(u.duration, 0.05);

    switch u.kind {
        case 0u: { return render_cottages(in.uv, aspect, t, dur); }
        case 1u: { return render_personal_best(in.uv, aspect, t, dur); }
        case 2u: { return render_plasma(in.uv, aspect, t, dur); }
        case 3u: { return render_phoenix(in.uv, aspect, t, dur); }
        case 4u: { return render_relay(in.uv, aspect, t, dur); }
        case 5u: { return render_runway(in.uv, aspect, t, dur); }
        case 6u: { return render_forge_glint(in.uv, aspect, t, dur); }
        case 7u: { return render_streak(in.uv, aspect, t, dur); }
        case 8u: { return render_convection(in.uv, aspect, t, dur); }
        default: { return render_cooldown_steam(in.uv, aspect, t, dur); }
    }
}
"#;

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn live_ctx() -> CelebrationCtx {
        CelebrationCtx {
            level: CelebrationLevel::Full,
            motion: true,
            focused: true,
            setup_open: false,
            demo: false,
            capture: false,
            initial_polls_pending: false,
        }
    }

    fn luminance(c: Color) -> f32 {
        let ch = |n: f32| {
            if n <= 0.04045 {
                n / 12.92
            } else {
                ((n + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * ch(c.r) + 0.7152 * ch(c.g) + 0.0722 * ch(c.b)
    }

    fn contrast(a: Color, b: Color) -> f32 {
        let (la, lb) = (luminance(a), luminance(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    #[test]
    fn all_ten_kinds_roundtrip_slugs_and_have_valid_metadata() {
        assert_eq!(CelebrationKind::ALL.len(), 10);
        for kind in CelebrationKind::ALL {
            let slug = kind.slug();
            assert_eq!(CelebrationKind::from_slug(slug), Some(kind));
            assert_eq!(
                CelebrationKind::from_slug(&format!("  {}  ", slug.to_uppercase())),
                Some(kind)
            );
            assert!(!kind.title().is_empty());
            assert!(!kind.trigger_hint().is_empty());
            let anim = kind.duration(false);
            let reduced = kind.duration(true);
            assert!((Duration::from_millis(1_500)..=Duration::from_millis(4_200)).contains(&anim));
            assert!(
                (Duration::from_millis(1_400)..=Duration::from_millis(2_600)).contains(&reduced)
            );
            let cap = kind.default_capture_time_secs();
            assert!(cap.is_finite() && cap > 0.0 && cap < anim.as_secs_f32());
            let sample = kind.sample_preview_payload();
            assert!(!sample.headline.is_empty());
            assert!(!sample.detail.is_empty());
            assert!(!sample.badge.is_empty());
        }
        assert_eq!(CelebrationKind::from_slug("unknown-kind"), None);
    }

    #[test]
    fn startup_settle_blocks_milestone_storm_until_settled() {
        let t0 = Instant::now();
        let mut st = CelebrationState::new(t0);
        assert!(!st.is_settled());
        assert!(!st.is_active());
        assert!(!st.is_animating());

        // Cannot settle before STARTUP_SETTLE or while polls are pending.
        st.settle(t0 + Duration::from_secs(2), false);
        assert!(!st.is_settled());
        st.settle(t0 + Duration::from_secs(4), true);
        assert!(!st.is_settled());

        assert!(
            st.trigger(
                CelebrationKind::ThatchedRoofCottages,
                CelebrationKind::ThatchedRoofCottages.sample_preview_payload(),
                live_ctx(),
                t0 + Duration::from_secs(4),
            )
            .is_none()
        );

        st.settle(t0 + Duration::from_secs(4), false);
        assert!(st.is_settled());

        let deadline = st
            .trigger(
                CelebrationKind::ThatchedRoofCottages,
                CelebrationKind::ThatchedRoofCottages.sample_preview_payload(),
                live_ctx(),
                t0 + Duration::from_secs(4),
            )
            .expect("should fire once settled");
        assert!(st.is_active());
        assert!(st.is_animating());
        assert_eq!(
            deadline.duration,
            CelebrationKind::ThatchedRoofCottages.duration(false)
        );
    }

    #[test]
    fn suppression_guards_level_off_subtle_and_reduced_motion() {
        let t0 = Instant::now();
        let mut st = CelebrationState::new(t0);
        st.settle(t0 + Duration::from_secs(4), false);

        for blocked in [
            CelebrationCtx {
                level: CelebrationLevel::Off,
                ..live_ctx()
            },
            CelebrationCtx {
                demo: true,
                ..live_ctx()
            },
            CelebrationCtx {
                capture: true,
                ..live_ctx()
            },
            CelebrationCtx {
                setup_open: true,
                ..live_ctx()
            },
            CelebrationCtx {
                focused: false,
                ..live_ctx()
            },
        ] {
            let mut copy = st.clone();
            assert!(
                copy.trigger(
                    CelebrationKind::PersonalBest,
                    CelebrationKind::PersonalBest.sample_preview_payload(),
                    blocked,
                    t0 + Duration::from_secs(5),
                )
                .is_none()
            );
            assert!(!copy.is_active());
        }

        // Once settled, a periodic poll flag must NOT drop live milestone transitions.
        let mut post_settle_poll = st.clone();
        assert!(
            post_settle_poll
                .trigger(
                    CelebrationKind::ForgeGlint,
                    CelebrationKind::ForgeGlint.sample_preview_payload(),
                    CelebrationCtx {
                        initial_polls_pending: true,
                        ..live_ctx()
                    },
                    t0 + Duration::from_secs(5),
                )
                .is_some()
        );

        // Subtle level maps to SubtleToast and never animates.
        let subtle_ctx = CelebrationCtx {
            level: CelebrationLevel::Subtle,
            ..live_ctx()
        };
        let mut s_copy = st.clone();
        assert!(
            s_copy
                .trigger(
                    CelebrationKind::PlasmaOverdrive,
                    CelebrationKind::PlasmaOverdrive.sample_preview_payload(),
                    subtle_ctx,
                    t0 + Duration::from_secs(5),
                )
                .is_some()
        );
        assert!(s_copy.is_active());
        assert!(!s_copy.is_animating());
        assert_eq!(s_copy.active().unwrap().mode, CelebrationMode::SubtleToast);

        // Reduced motion maps to StaticReducedMotion and never drives frame ticks.
        let static_ctx = CelebrationCtx {
            motion: false,
            ..live_ctx()
        };
        let dl = st
            .trigger(
                CelebrationKind::PhoenixRebirth,
                CelebrationKind::PhoenixRebirth.sample_preview_payload(),
                static_ctx,
                t0 + Duration::from_secs(5),
            )
            .expect("reduced motion card");
        assert!(st.is_active());
        assert!(!st.is_animating());
        assert_eq!(
            st.active().unwrap().mode,
            CelebrationMode::StaticReducedMotion
        );
        assert!(!st.expire(dl.generation + 1, t0 + Duration::from_secs(8)));
        assert!(st.is_active());
        assert!(st.expire(dl.generation, t0 + Duration::from_secs(8)));
        assert!(!st.is_active());
    }

    #[test]
    fn priority_and_per_kind_cooldown_rules() {
        let t0 = Instant::now();
        let mut st = CelebrationState::new(t0);
        st.settle(t0 + Duration::from_secs(4), false);

        // Tier 2 flourish triggers cleanly.
        assert!(
            st.trigger(
                CelebrationKind::IgnitionRelay,
                CelebrationKind::IgnitionRelay.sample_preview_payload(),
                live_ctx(),
                t0 + Duration::from_secs(5),
            )
            .is_some()
        );
        assert_eq!(st.active().unwrap().kind, CelebrationKind::IgnitionRelay);

        // Tier 1 spectacle supersedes an active Tier 2 flourish.
        assert!(
            st.trigger(
                CelebrationKind::PersonalBest,
                CelebrationKind::PersonalBest.sample_preview_payload(),
                live_ctx(),
                t0 + Duration::from_secs(6),
            )
            .is_some()
        );
        assert_eq!(st.active().unwrap().kind, CelebrationKind::PersonalBest);

        // Tier 2 flourish MUST NOT stomp an active Tier 1 spectacle.
        assert!(
            st.trigger(
                CelebrationKind::ForgeGlint,
                CelebrationKind::ForgeGlint.sample_preview_payload(),
                live_ctx(),
                t0 + Duration::from_secs(7),
            )
            .is_none()
        );
        assert_eq!(st.active().unwrap().kind, CelebrationKind::PersonalBest);

        // Dismiss and check cooldowns: PersonalBest blocked for 300s, IgnitionRelay for 45s.
        st.dismiss(t0 + Duration::from_secs(7));
        assert!(!st.is_active());
        assert!(
            st.trigger(
                CelebrationKind::PersonalBest,
                CelebrationKind::PersonalBest.sample_preview_payload(),
                live_ctx(),
                t0 + Duration::from_secs(100),
            )
            .is_none()
        );
        assert!(
            st.trigger(
                CelebrationKind::IgnitionRelay,
                CelebrationKind::IgnitionRelay.sample_preview_payload(),
                live_ctx(),
                t0 + Duration::from_secs(40),
            )
            .is_none()
        );
        assert!(
            st.trigger(
                CelebrationKind::IgnitionRelay,
                CelebrationKind::IgnitionRelay.sample_preview_payload(),
                live_ctx(),
                t0 + Duration::from_secs(55),
            )
            .is_some()
        );
        st.dismiss(t0 + Duration::from_secs(55));
        assert!(
            st.trigger(
                CelebrationKind::PersonalBest,
                CelebrationKind::PersonalBest.sample_preview_payload(),
                live_ctx(),
                t0 + Duration::from_secs(310),
            )
            .is_some()
        );
    }

    #[test]
    fn preview_and_capture_freeze_bypass_guards_safely() {
        let t0 = Instant::now();
        let mut st = CelebrationState::new(t0);

        // Preview works even while unsettled and level == Off.
        let dl = st.trigger_preview(
            CelebrationKind::ThatchedRoofCottages,
            true,
            CelebrationLevel::Off,
            t0 + Duration::from_secs(1),
        );
        assert!(st.is_active());
        assert!(st.is_animating());
        assert!(st.active().unwrap().is_preview);
        assert!(st.active().unwrap().payload.badge.contains("Preview"));
        assert!(!st.is_settled());
        assert!(st.expire(dl.generation, t0 + Duration::from_secs(6)));
        assert!(!st.is_active());

        // CaptureFrozen handles NaN/Inf safely and never expires or animates.
        st.freeze_for_capture(
            CelebrationKind::PlasmaOverdrive,
            Some(f32::NAN),
            t0 + Duration::from_secs(2),
        );
        assert!(st.is_active());
        assert!(!st.is_animating());
        assert!(
            (st.elapsed_secs(t0 + Duration::from_secs(99))
                - CelebrationKind::PlasmaOverdrive.default_capture_time_secs())
            .abs()
                < 1e-5
        );
        let generation = st.active().unwrap().generation;
        assert!(!st.expire(generation, t0 + Duration::from_secs(99)));
        assert!(st.is_active());
    }

    #[test]
    fn calculators_handle_hostile_floats_and_boundaries() {
        assert_eq!(next_crossed_token_tier(99_999_999, 0), None);
        assert_eq!(next_crossed_token_tier(100_000_000, 0), Some(100_000_000));
        assert_eq!(next_crossed_token_tier(150_000_000, 100_000_000), None);
        assert_eq!(
            next_crossed_token_tier(1_200_000_000, 100_000_000),
            Some(1_000_000_000)
        );
        assert_eq!(
            next_crossed_token_tier(12_000_000_000, 0),
            Some(10_000_000_000)
        );

        assert_eq!(next_crossed_streak_tier(6, 0), None);
        assert_eq!(next_crossed_streak_tier(7, 0), Some(7));
        assert_eq!(next_crossed_streak_tier(29, 7), None);
        assert_eq!(next_crossed_streak_tier(30, 7), Some(30));
        assert_eq!(next_crossed_streak_tier(105, 30), Some(100));

        for hostile in [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            -500_000.0,
            249_999.0,
            1_000_000_000_001.0,
            f64::MAX,
        ] {
            assert_eq!(check_personal_best(hostile, 0.0), None);
        }
        assert_eq!(
            check_personal_best(MAX_PERSONAL_BEST_TPM, 0.0),
            Some(MAX_PERSONAL_BEST_TPM)
        );
        assert!(
            trogdor::model::MilestoneRecords {
                best_tpm: MAX_PERSONAL_BEST_TPM,
                ..Default::default()
            }
            .validate()
            .is_ok()
        );
        assert_eq!(check_personal_best(250_000.0, 0.0), Some(250_000.0));
        assert_eq!(check_personal_best(260_000.0, 250_000.0), None);
        assert_eq!(check_personal_best(265_000.0, 250_000.0), Some(265_000.0));
        assert_eq!(check_personal_best(500_000.0, 490_000.0), Some(500_000.0));
        assert_eq!(
            check_personal_best(1_000_000.0, f64::NAN),
            Some(1_000_000.0)
        );

        assert_eq!(format_token_milestone(100_000_000), "100M");
        assert_eq!(format_token_milestone(1_000_000_000), "1B");
        assert_eq!(format_token_milestone(10_000_000_000), "10B");
        assert_eq!(format_token_milestone(1_500_000_000), "1.5B");
        assert_eq!(format_token_milestone(2_000_000_000_000), "2T");
    }

    #[test]
    fn payload_sanitizes_control_and_bidi_chars_and_bounds_length() {
        let hostile = CelebrationPayload::new(
            "\u{202E}EVIL\x00\x07\nHEADLINE".repeat(8),
            "detail\r\n\t\u{2066}hidden".repeat(20),
            "badge\x1b[31mred".repeat(6),
        );
        assert!(hostile.headline.chars().count() <= MAX_HEADLINE_CHARS);
        assert!(hostile.detail.chars().count() <= MAX_DETAIL_CHARS);
        assert!(hostile.badge.chars().count() <= MAX_BADGE_CHARS);
        assert!(!hostile.headline.contains('\u{202E}'));
        assert!(!hostile.headline.contains('\0'));
        assert!(!hostile.detail.contains('\u{2066}'));
        assert!(!hostile.badge.contains('\x1b'));
    }

    #[test]
    fn uniform_layout_and_five_theme_aaa_contrast() {
        assert_eq!(std::mem::size_of::<CelebrationUniform>(), 160);
        for theme in DesktopTheme::ALL {
            let pal = palette(theme);
            assert_eq!(pal.card_bg.a, 1.0, "{theme}: card_bg must be opaque");
            assert_eq!(pal.pill_bg.a, 1.0, "{theme}: pill_bg must be opaque");
            assert!(
                contrast(pal.card_ink, pal.card_bg) >= 7.0,
                "{theme}: card_ink contrast {:.2} < 7.0",
                contrast(pal.card_ink, pal.card_bg)
            );
            assert!(
                contrast(pal.card_muted, pal.card_bg) >= 7.0,
                "{theme}: card_muted contrast {:.2} < 7.0",
                contrast(pal.card_muted, pal.card_bg)
            );
            assert!(
                contrast(pal.pill_ink, pal.pill_bg) >= 7.0,
                "{theme}: pill_ink contrast {:.2} < 7.0",
                contrast(pal.pill_ink, pal.pill_bg)
            );
        }
    }

    #[tokio::test]
    async fn celebrations_wgsl_compiles_with_pipeline() {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
        else {
            return;
        };
        let Ok((device, queue)) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
        else {
            return;
        };
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let _pipeline = <CelebrationPipeline as shader::Pipeline>::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
        );
        let err = device.pop_error_scope().await;
        assert!(
            err.is_none(),
            "celebrations WGSL validation failed: {err:?}"
        );
    }

    #[test]
    fn priority_matrix_preview_protection_and_lifecycle_hooks() {
        let t0 = Instant::now();
        let mut st = CelebrationState::new(t0);
        st.settle(t0 + Duration::from_secs(4), false);

        // 1) Tier 2/3 cannot stomp an active Tier 2/3.
        assert!(
            st.trigger(
                CelebrationKind::IgnitionRelay,
                CelebrationKind::IgnitionRelay.sample_preview_payload(),
                live_ctx(),
                t0 + Duration::from_secs(5),
            )
            .is_some()
        );
        assert!(
            st.trigger(
                CelebrationKind::ForgeGlint,
                CelebrationKind::ForgeGlint.sample_preview_payload(),
                live_ctx(),
                t0 + Duration::from_secs(5) + Duration::from_millis(200),
            )
            .is_none()
        );
        assert_eq!(st.active().unwrap().kind, CelebrationKind::IgnitionRelay);

        // 2) Tier 1 supersedes Tier 2/3 in Full mode.
        assert!(
            st.trigger(
                CelebrationKind::PersonalBest,
                CelebrationKind::PersonalBest.sample_preview_payload(),
                live_ctx(),
                t0 + Duration::from_secs(5) + Duration::from_millis(400),
            )
            .is_some()
        );
        assert_eq!(st.active().unwrap().kind, CelebrationKind::PersonalBest);

        // 3) on_motion_changed(false) downgrades active Animated -> StaticReducedMotion.
        assert!(st.is_animating());
        st.on_motion_changed(false);
        assert!(st.is_active());
        assert!(!st.is_animating());
        assert_eq!(
            st.active().unwrap().mode,
            CelebrationMode::StaticReducedMotion
        );

        // 4) on_focus_changed(true, now) clears an expired overlay cleanly.
        st.on_focus_changed(true, t0 + Duration::from_secs(20));
        assert!(!st.is_active());

        // 5) Subtle mode: Tier 1 supersedes Tier 2/3, and Tier 2/3 cannot stomp Tier 1 in Subtle.
        let subtle_ctx = CelebrationCtx {
            level: CelebrationLevel::Subtle,
            ..live_ctx()
        };
        assert!(
            st.trigger(
                CelebrationKind::RunwayIgnition,
                CelebrationKind::RunwayIgnition.sample_preview_payload(),
                subtle_ctx,
                t0 + Duration::from_secs(25),
            )
            .is_some()
        );
        assert!(
            st.trigger(
                CelebrationKind::PhoenixRebirth,
                CelebrationKind::PhoenixRebirth.sample_preview_payload(),
                subtle_ctx,
                t0 + Duration::from_secs(25) + Duration::from_millis(200),
            )
            .is_some()
        );
        assert_eq!(st.active().unwrap().kind, CelebrationKind::PhoenixRebirth);
        assert_eq!(st.active().unwrap().mode, CelebrationMode::SubtleToast);
        assert!(
            st.trigger(
                CelebrationKind::CooldownSteam,
                CelebrationKind::CooldownSteam.sample_preview_payload(),
                subtle_ctx,
                t0 + Duration::from_secs(25) + Duration::from_millis(400),
            )
            .is_none()
        );
        assert_eq!(st.active().unwrap().kind, CelebrationKind::PhoenixRebirth);
        st.dismiss(t0 + Duration::from_secs(26));

        // 6) Live trigger() cannot stomp an active Tier 2/3 preview, and preview does NOT
        // consume per-kind live cooldowns; on_frame(now) expires cleanly.
        let _preview = st.trigger_preview(
            CelebrationKind::StreakUpgrade,
            true,
            CelebrationLevel::Full,
            t0 + Duration::from_secs(30),
        );
        assert!(
            st.trigger(
                CelebrationKind::PlasmaOverdrive,
                CelebrationKind::PlasmaOverdrive.sample_preview_payload(),
                live_ctx(),
                t0 + Duration::from_secs(30) + Duration::from_millis(300),
            )
            .is_none()
        );
        assert_eq!(st.active().unwrap().kind, CelebrationKind::StreakUpgrade);
        assert!(!st.on_frame(t0 + Duration::from_secs(31)));
        assert!(st.on_frame(t0 + Duration::from_secs(35)));
        assert!(!st.is_active());

        // StreakUpgrade live trigger succeeds right after its preview (cooldown unconsumed).
        assert!(
            st.trigger(
                CelebrationKind::StreakUpgrade,
                CelebrationKind::StreakUpgrade.sample_preview_payload(),
                live_ctx(),
                t0 + Duration::from_secs(36),
            )
            .is_some()
        );
    }
}
