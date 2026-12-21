//! Milestone Celebrations Engine:
//! pure clock-injected state machine (`CelebrationState`), deterministic capture frames
//! (`CaptureFrozen(f32)`), 10 unmistakably Trogdor-the-Burninator medieval dragon-fire &
//! AI-token celebrations powered by Trogdor's real 2D GPU Navier-Stokes `FluidSim`,
//! GPU-textured high-res Hero Trogdor sprite with dynamic firelight rim lighting,
//! Planckian Blackbody T^4 fire (zero plasma/cyan/green steam), `MedievalTokenSceneWidget`,
//! 5-theme WCAG AAA HUD cards, reduced-motion support, and non-blocking Tier 2/3 flourishes.

use super::appearance::{
    Colors, compact, font_mono_bold, font_semibold, primary, sanitize_display, secondary,
};
use super::fluid::{FluidSim, SimConfig, StepInput, StickInput, Wind3D};
use super::icon;
use iced::{
    Alignment, Border, Color, Element, Fill, Font, Length, Point, Rectangle, Shadow, Size, Vector,
    advanced::{
        Layout, Renderer as _, Text as RawText, Widget, layout, renderer, text as adv_text,
        widget::Tree,
    },
    alignment,
    font::Weight,
    mouse, wgpu,
    widget::{Space, button, column, container, mouse_area, opaque, row, shader, stack, text},
};
use std::time::{Duration, Instant};
use trogdor::model::{CelebrationLevel, DesktopTheme};

pub const STARTUP_SETTLE: Duration = Duration::from_secs(3);
pub const SPECTACLE_COOLDOWN: Duration = Duration::from_secs(300);
pub const FLOURISH_COOLDOWN: Duration = Duration::from_secs(45);
pub const PENDING_CELEBRATION_TTL: Duration = Duration::from_secs(15 * 60);

pub const TOKEN_MILESTONES: [u64; 3] = [100_000_000, 1_000_000_000, 10_000_000_000];
pub const PERSONAL_BEST_LADDER: [f64; 5] =
    [250_000.0, 500_000.0, 1_000_000.0, 2_500_000.0, 5_000_000.0];
pub const PLASMA_OVERDRIVE_TPM: f64 = 5_000_000.0;
pub const PLASMA_OVERDRIVE_REARM_TPM: f64 = 4_000_000.0;
pub const THERMAL_CONVECTION_TPM: f64 = 100_000.0;
pub const THERMAL_CONVECTION_REARM_TPM: f64 = 75_000.0;
pub const MAX_PERSONAL_BEST_TPM: f64 = 1_000_000_000_000.0;
pub const STREAK_MILESTONES: [u32; 3] = [7, 30, 100];

const MAX_HEADLINE_CHARS: usize = 64;
const MAX_DETAIL_CHARS: usize = 140;
const MAX_BADGE_CHARS: usize = 36;

// Verified programmatically against assets/brand/options/02-burninator-ink/trogdor-splash-rgba.png (601x768).
const HERO_ASPECT: f32 = 601.0 / 768.0;
const SNOUT_ANCHOR_UV: (f32, f32) = (0.1326, 0.3714);
const BODY_PIVOT_UV: (f32, f32) = (0.48, 0.56);

const CELEB_FIXED_DT: f32 = 1.0 / 60.0;
const CELEB_MAX_WARMUP_STEPS: u32 = 76;

/// All 10 in-app milestone celebrations, ordered from Tier 1 spectacles to Tier 2/3 flourishes.
/// Every scene stars GPU-textured Hero Trogdor breathing real Navier-Stokes Planckian dragon fire
/// into a medieval dragon + AI token vignette.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CelebrationKind {
    /// Tier 1 (4.0s, dismissible): Trogdor swoops high right-to-left torching 7 silhouetted
    /// medieval thatched-roof AI token cottages while panicking AI token pills scatter & char.
    ThatchedRoofCottages,
    /// Tier 1 (3.8s, dismissible): Trogdor hits an Olympic overhead PR barbell lift on a hardwood
    /// platform while spitting theme-colored flames everywhere, then lights up all 3 white judges' lights.
    PersonalBest,
    /// Tier 1 (4.2s, dismissible): White-hot ancient dragon firestorm (5M+ tok/min) — Trogdor
    /// unleashes a colossal volcanic Navier-Stokes inferno across 18 incandescent AI tokens.
    PlasmaOverdrive,
    /// Tier 1 (3.2s, dismissible): Trogdor rises out of a glowing medieval ember-bed hearth,
    /// re-forging charred exhausted quota pills mid-air into gleaming golden 100% READY tokens.
    PhoenixRebirth,
    /// Tier 2 (2.2s, non-blocking): Trogdor flies left-to-right between two medieval castle towers,
    /// breathing a dragon-fire trail to light the right tower's brazier as AI context scrolls follow.
    IgnitionRelay,
    /// Tier 2 (2.0s, non-blocking): Trogdor glides right-to-left along a crenellated castle parapet
    /// igniting 7 wrought-iron signal braziers beneath provider/AI banners.
    RunwayIgnition,
    /// Tier 2 (1.9s, non-blocking): Trogdor perches behind a medieval mound of glowing gold treasure,
    /// puffing warm dragon fire across gleaming golden AI reset token coins.
    ForgeGlint,
    /// Tier 2 (2.4s, non-blocking): Trogdor stands guard roaring beside a wrought-iron medieval
    /// heraldic heater shield framed by twin blazing dragon-fire plumes & reign banners.
    StreakUpgrade,
    /// Tier 2/3 (2.2s, non-blocking): Trogdor crouches beside a wrought-iron medieval hearth grate
    /// heaped with glowing dragon coals, breathing an energetic upward fire draft lifting AI embers.
    ThermalConvection,
    /// Tier 2 (2.0s, non-blocking): Trogdor puffs a sharp golden-orange dragon-fire re-ignition burst
    /// onto a medieval blacksmith anvil, shattering a charred `429` shackle token into hot sparks.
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
            "plasma" | "plasma-overdrive" | "plasma_overdrive" | "inferno" => {
                Some(Self::PlasmaOverdrive)
            }
            "phoenix" | "phoenix-rebirth" | "phoenix_rebirth" | "reborn" => {
                Some(Self::PhoenixRebirth)
            }
            "relay" | "ignition-relay" | "ignition_relay" | "torch-relay" => {
                Some(Self::IgnitionRelay)
            }
            "runway" | "runway-ignition" | "runway_ignition" | "braziers" => {
                Some(Self::RunwayIgnition)
            }
            "forge-glint" | "forge_glint" | "glint" | "hoard" => Some(Self::ForgeGlint),
            "streak" | "streak-upgrade" | "streak_upgrade" | "reign" => Some(Self::StreakUpgrade),
            "convection" | "thermal-convection" | "thermal_convection" | "draft" => {
                Some(Self::ThermalConvection)
            }
            "cooldown-steam" | "cooldown_steam" | "steam" | "bellows" => Some(Self::CooldownSteam),
            _ => None,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::ThatchedRoofCottages => "Thatched-Roof Token Cottages",
            Self::PersonalBest => "Olympic PR Lift · Personal Best",
            Self::PlasmaOverdrive => "Dragon Inferno (5M+ tok/min)",
            Self::PhoenixRebirth => "Dragon Reborn · 100% Quota",
            Self::IgnitionRelay => "Dragon Torch Relay",
            Self::RunwayIgnition => "Castle Signal Braziers",
            Self::ForgeGlint => "Dragon's Token Hoard",
            Self::StreakUpgrade => "Dragon's Hearth Reign",
            Self::ThermalConvection => "Burninator's Hearth Draft",
            Self::CooldownSteam => "Forge Bellows Reignited",
        }
    }

    pub fn trigger_hint(self) -> &'static str {
        match self {
            Self::ThatchedRoofCottages => "100M / 1B / 10B cumulative tokens",
            Self::PersonalBest => "New peak tok/min record (250k+)",
            Self::PlasmaOverdrive => "5M+ tok/min volcanic dragon firestorm",
            Self::PhoenixRebirth => "Exhausted account resets back to 100%",
            Self::IgnitionRelay => "Seamless account switch or Maestro rollover",
            Self::RunwayIgnition => "All accounts verified online after recovery",
            Self::ForgeGlint => "New banked quota reset credits discovered",
            Self::StreakUpgrade => "7d / 30d / 100d consecutive coding streak",
            Self::ThermalConvection => "Live usage chart sparks above 100k tok/min",
            Self::CooldownSteam => "HTTP 429 cooldown cleared back to ready",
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

    /// Relative priority when deciding which queued celebration wins a single pending slot
    /// while unfocused or when multiple milestones land on the same tick (higher wins).
    pub const fn priority(self) -> u8 {
        match self {
            Self::ThatchedRoofCottages => 100,
            Self::PlasmaOverdrive => 90,
            Self::PersonalBest => 85,
            Self::PhoenixRebirth => 80,
            Self::StreakUpgrade => 70,
            Self::IgnitionRelay => 60,
            Self::RunwayIgnition => 55,
            Self::ForgeGlint => 50,
            Self::CooldownSteam => 45,
            Self::ThermalConvection => 35,
        }
    }

    pub fn duration(self, reduced_motion: bool) -> Duration {
        let ms = if reduced_motion {
            match self {
                Self::ThatchedRoofCottages => 2_600,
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
                Self::ThatchedRoofCottages => 4_000,
                Self::PersonalBest => 3_800,
                Self::PlasmaOverdrive => 4_200,
                Self::PhoenixRebirth => 3_200,
                Self::IgnitionRelay => 2_200,
                Self::RunwayIgnition => 2_000,
                Self::ForgeGlint => 1_900,
                Self::StreakUpgrade => 2_400,
                Self::ThermalConvection => 2_200,
                Self::CooldownSteam => 2_000,
            }
        };
        Duration::from_millis(ms)
    }

    pub fn default_capture_time_secs(self) -> f32 {
        match self {
            Self::ThatchedRoofCottages => 2.10,
            Self::PersonalBest => 2.60,
            Self::PlasmaOverdrive => 2.05,
            Self::PhoenixRebirth => 1.65,
            Self::IgnitionRelay => 1.15,
            Self::RunwayIgnition => 1.05,
            Self::ForgeGlint => 0.98,
            Self::StreakUpgrade => 1.25,
            Self::ThermalConvection => 1.15,
            Self::CooldownSteam => 1.05,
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
                "Overhead PR locked out — three white lights, good lift!",
                "1.68M tok/min",
            ),
            Self::PlasmaOverdrive => CelebrationPayload::new(
                "DRAGON INFERNO",
                "Five million tokens a minute — ancient dragon firestorm unleashed.",
                "5.42M tok/min",
            ),
            Self::PhoenixRebirth => CelebrationPayload::new(
                "DRAGON REBORN",
                "Claude Pro quota cleared the ashes and snapped back to 100%.",
                "100% Ready",
            ),
            Self::IgnitionRelay => CelebrationPayload::new(
                "DRAGON TORCH RELAY",
                "Context scrolls carried cleanly from Claude Primary to Codex Reserve.",
                "Rollover",
            ),
            Self::RunwayIgnition => CelebrationPayload::new(
                "CASTLE BRAZIERS LIT",
                "Every configured account verified online along the ramparts.",
                "4 / 4 Lit",
            ),
            Self::ForgeGlint => CelebrationPayload::new(
                "DRAGON'S TOKEN HOARD",
                "Fresh quota reset credits discovered and added to the hoard.",
                "+2 Resets",
            ),
            Self::StreakUpgrade => CelebrationPayload::new(
                "30-DAY HEARTH REIGN",
                "Thirty consecutive days guarding the Burninator's hearth.",
                "30D Reign",
            ),
            Self::ThermalConvection => CelebrationPayload::new(
                "HEARTH DRAFT STOKED",
                "Live token burn roaring above 100k tok/min on the grate.",
                "100K+ Burn",
            ),
            Self::CooldownSteam => CelebrationPayload::new(
                "FORGE REIGNITED",
                "Codex Reserve broke free of rate-limit cooldown and relit the forge.",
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
            Self::PersonalBest => "OLYMPIC PR LIFT · PERSONAL RECORD",
            Self::PlasmaOverdrive => "5M+ TOK/MIN DRAGON INFERNO",
            Self::PhoenixRebirth => "100% QUOTA REBORN",
            Self::IgnitionRelay => "DRAGON TORCH RELAY",
            Self::RunwayIgnition => "CASTLE SIGNAL BRAZIERS",
            Self::ForgeGlint => "TOKEN HOARD DISCOVERED",
            Self::StreakUpgrade => "DRAGON'S HEARTH REIGN",
            Self::ThermalConvection => "HEARTH DRAFT OVERDRIVE",
            Self::CooldownSteam => "FORGE BELLOWS REIGNITED",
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

    pub fn is_on_cooldown(&self, kind: CelebrationKind, now: Instant) -> bool {
        self.cooldowns[kind.index()].is_some_and(|until| now < until)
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

        if self.cooldowns[kind.index()].is_some_and(|until| now < until) {
            return None;
        }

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
// 5-Theme HUD Palette Discipline (>= 7.0:1 WCAG AAA Contrast Across All Themes)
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
    fire_accent: Color,
    gold_accent: Color,
    silhouette: Color,
    // Medieval token widget colors (warm dragon-fire & parchment/iron palette)
    token_bg: Color,
    token_border: Color,
    token_ink: Color,
    gold_bg: Color,
    gold_border: Color,
    gold_ink: Color,
    cinder_bg: Color,
    cinder_ink: Color,
    crack_hot: Color,
    crack_mid: Color,
    flash_bg: Color,
    flash_border: Color,
    ash: Color,
    spark: Color,
    callout_bg: Color,
    callout_ink: Color,
}

fn palette(theme: DesktopTheme) -> CelebrationPalette {
    let is_paper = theme == DesktopTheme::Paper;
    match theme {
        DesktopTheme::Graphite => CelebrationPalette {
            veil: Color::from_rgba8(11, 13, 18, 0.68),
            card_bg: Color::from_rgb8(20, 24, 32),
            card_ink: Color::from_rgb8(246, 247, 250),
            card_muted: Color::from_rgb8(192, 202, 216),
            card_border: Color::from_rgb8(255, 162, 86),
            card_shadow: Color::from_rgba8(0, 0, 0, 0.52),
            pill_bg: Color::from_rgb8(42, 26, 18),
            pill_border: Color::from_rgb8(255, 176, 102),
            pill_ink: Color::from_rgb8(255, 229, 194),
            fire_accent: Color::from_rgb8(255, 118, 34),
            gold_accent: Color::from_rgb8(255, 204, 92),
            silhouette: Color::from_rgb8(22, 20, 26),
            token_bg: Color::from_rgb8(36, 30, 28),
            token_border: Color::from_rgb8(174, 128, 88),
            token_ink: Color::from_rgb8(255, 238, 214),
            gold_bg: Color::from_rgb8(54, 34, 12),
            gold_border: Color::from_rgb8(255, 208, 88),
            gold_ink: Color::from_rgb8(255, 240, 192),
            cinder_bg: Color::from_rgb8(24, 18, 16),
            cinder_ink: Color::from_rgb8(176, 164, 154),
            crack_hot: Color::from_rgb8(255, 228, 132),
            crack_mid: Color::from_rgb8(255, 108, 24),
            flash_bg: Color::from_rgb8(255, 244, 210),
            flash_border: Color::from_rgb8(255, 178, 64),
            ash: Color::from_rgb8(146, 134, 124),
            spark: Color::from_rgb8(255, 196, 82),
            callout_bg: Color::from_rgb8(48, 20, 12),
            callout_ink: Color::from_rgb8(255, 232, 168),
        },
        DesktopTheme::Midnight => CelebrationPalette {
            veil: Color::from_rgba8(8, 12, 24, 0.72),
            card_bg: Color::from_rgb8(15, 23, 40),
            card_ink: Color::from_rgb8(242, 246, 255),
            card_muted: Color::from_rgb8(188, 205, 232),
            card_border: Color::from_rgb8(99, 197, 255),
            card_shadow: Color::from_rgba8(0, 4, 16, 0.56),
            pill_bg: Color::from_rgb8(16, 36, 66),
            pill_border: Color::from_rgb8(99, 197, 255),
            pill_ink: Color::from_rgb8(224, 246, 255),
            fire_accent: Color::from_rgb8(66, 184, 255),
            gold_accent: Color::from_rgb8(136, 224, 255),
            silhouette: Color::from_rgb8(14, 18, 30),
            token_bg: Color::from_rgb8(21, 34, 57),
            token_border: Color::from_rgb8(82, 134, 186),
            token_ink: Color::from_rgb8(239, 244, 255),
            gold_bg: Color::from_rgb8(18, 40, 74),
            gold_border: Color::from_rgb8(116, 212, 255),
            gold_ink: Color::from_rgb8(232, 248, 255),
            cinder_bg: Color::from_rgb8(12, 20, 38),
            cinder_ink: Color::from_rgb8(154, 176, 206),
            crack_hot: Color::from_rgb8(181, 240, 255),
            crack_mid: Color::from_rgb8(56, 198, 255),
            flash_bg: Color::from_rgb8(228, 248, 255),
            flash_border: Color::from_rgb8(99, 197, 255),
            ash: Color::from_rgb8(126, 148, 178),
            spark: Color::from_rgb8(120, 222, 255),
            callout_bg: Color::from_rgb8(14, 34, 68),
            callout_ink: Color::from_rgb8(224, 246, 255),
        },
        DesktopTheme::Paper => {
            let _ = is_paper;
            CelebrationPalette {
                veil: Color::from_rgba8(236, 232, 224, 0.74),
                card_bg: Color::from_rgb8(255, 255, 255),
                card_ink: Color::from_rgb8(18, 22, 30),
                card_muted: Color::from_rgb8(54, 62, 74),
                card_border: Color::from_rgb8(178, 66, 18),
                card_shadow: Color::from_rgba8(20, 16, 12, 0.20),
                pill_bg: Color::from_rgb8(255, 240, 226),
                pill_border: Color::from_rgb8(178, 66, 18),
                pill_ink: Color::from_rgb8(122, 34, 6),
                fire_accent: Color::from_rgb8(212, 68, 18),
                gold_accent: Color::from_rgb8(186, 112, 16),
                silhouette: Color::from_rgb8(36, 30, 28),
                token_bg: Color::from_rgb8(252, 244, 232),
                token_border: Color::from_rgb8(152, 84, 34),
                token_ink: Color::from_rgb8(42, 24, 12),
                gold_bg: Color::from_rgb8(255, 238, 192),
                gold_border: Color::from_rgb8(178, 102, 14),
                gold_ink: Color::from_rgb8(72, 34, 4),
                cinder_bg: Color::from_rgb8(34, 24, 20),
                cinder_ink: Color::from_rgb8(188, 174, 164),
                crack_hot: Color::from_rgb8(255, 212, 92),
                crack_mid: Color::from_rgb8(224, 72, 16),
                flash_bg: Color::from_rgb8(255, 242, 196),
                flash_border: Color::from_rgb8(216, 86, 18),
                ash: Color::from_rgb8(156, 144, 134),
                spark: Color::from_rgb8(228, 96, 18),
                callout_bg: Color::from_rgb8(64, 22, 10),
                callout_ink: Color::from_rgb8(255, 236, 184),
            }
        }
        DesktopTheme::DreSynth => CelebrationPalette {
            veil: Color::from_rgba8(13, 2, 33, 0.74),
            card_bg: Color::from_rgb8(20, 8, 38),
            card_ink: Color::from_rgb8(246, 240, 255),
            card_muted: Color::from_rgb8(202, 188, 232),
            card_border: Color::from_rgb8(0, 224, 184),
            card_shadow: Color::from_rgba8(6, 0, 16, 0.62),
            pill_bg: Color::from_rgb8(34, 8, 60),
            pill_border: Color::from_rgb8(0, 245, 196),
            pill_ink: Color::from_rgb8(224, 255, 248),
            fire_accent: Color::from_rgb8(0, 245, 196),
            gold_accent: Color::from_rgb8(255, 84, 232),
            silhouette: Color::from_rgb8(24, 10, 42),
            token_bg: Color::from_rgb8(24, 8, 52),
            token_border: Color::from_rgb8(0, 212, 170),
            token_ink: Color::from_rgb8(240, 234, 255),
            gold_bg: Color::from_rgb8(38, 10, 66),
            gold_border: Color::from_rgb8(0, 245, 196),
            gold_ink: Color::from_rgb8(224, 255, 248),
            cinder_bg: Color::from_rgb8(24, 4, 46),
            cinder_ink: Color::from_rgb8(184, 162, 214),
            crack_hot: Color::from_rgb8(0, 255, 204),
            crack_mid: Color::from_rgb8(255, 68, 238),
            flash_bg: Color::from_rgb8(224, 255, 248),
            flash_border: Color::from_rgb8(0, 255, 204),
            ash: Color::from_rgb8(154, 132, 184),
            spark: Color::from_rgb8(255, 68, 238),
            callout_bg: Color::from_rgb8(54, 8, 72),
            callout_ink: Color::from_rgb8(224, 255, 248),
        },
        DesktopTheme::Pedurple => CelebrationPalette {
            veil: Color::from_rgba8(18, 16, 26, 0.74),
            card_bg: Color::from_rgb8(28, 24, 40),
            card_ink: Color::from_rgb8(246, 245, 250),
            card_muted: Color::from_rgb8(198, 194, 218),
            card_border: Color::from_rgb8(176, 124, 255),
            card_shadow: Color::from_rgba8(0, 0, 10, 0.54),
            pill_bg: Color::from_rgb8(39, 25, 64),
            pill_border: Color::from_rgb8(176, 124, 255),
            pill_ink: Color::from_rgb8(242, 234, 255),
            fire_accent: Color::from_rgb8(166, 107, 255),
            gold_accent: Color::from_rgb8(208, 166, 255),
            silhouette: Color::from_rgb8(26, 20, 38),
            token_bg: Color::from_rgb8(43, 35, 60),
            token_border: Color::from_rgb8(146, 110, 212),
            token_ink: Color::from_rgb8(244, 243, 250),
            gold_bg: Color::from_rgb8(46, 28, 78),
            gold_border: Color::from_rgb8(192, 146, 255),
            gold_ink: Color::from_rgb8(244, 238, 255),
            cinder_bg: Color::from_rgb8(30, 22, 46),
            cinder_ink: Color::from_rgb8(186, 174, 212),
            crack_hot: Color::from_rgb8(208, 166, 255),
            crack_mid: Color::from_rgb8(145, 70, 255),
            flash_bg: Color::from_rgb8(242, 234, 255),
            flash_border: Color::from_rgb8(176, 124, 255),
            ash: Color::from_rgb8(156, 144, 182),
            spark: Color::from_rgb8(198, 148, 255),
            callout_bg: Color::from_rgb8(48, 26, 82),
            callout_ink: Color::from_rgb8(242, 234, 255),
        },
    }
}

fn kind_accent(kind: CelebrationKind, pal: CelebrationPalette) -> Color {
    match kind {
        CelebrationKind::ForgeGlint
        | CelebrationKind::PersonalBest
        | CelebrationKind::StreakUpgrade
        | CelebrationKind::PhoenixRebirth => pal.gold_accent,
        CelebrationKind::ThatchedRoofCottages
        | CelebrationKind::PlasmaOverdrive
        | CelebrationKind::IgnitionRelay
        | CelebrationKind::RunwayIgnition
        | CelebrationKind::ThermalConvection
        | CelebrationKind::CooldownSteam => pal.fire_accent,
    }
}

fn color_vec(c: Color, is_srgb: bool) -> [f32; 4] {
    if is_srgb {
        c.into_linear()
    } else {
        [c.r, c.g, c.b, c.a]
    }
}

#[inline]
fn clamp01(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = clamp01((x - edge0) / (edge1 - edge0).max(1e-5));
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - clamp01(t);
    1.0 - u * u * u
}

#[inline]
fn ease_out_back(t: f32) -> f32 {
    let u = clamp01(t) - 1.0;
    let c1 = 1.70158;
    let c3 = c1 + 1.0;
    1.0 + c3 * u * u * u + c1 * u * u
}

#[inline]
fn with_alpha(c: Color, a: f32) -> Color {
    Color {
        a: (c.a * clamp01(a)).clamp(0.0, 1.0),
        ..c
    }
}

#[inline]
fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let t = clamp01(t);
    Color {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

// ============================================================================
// Scene Choreography Engine (Hero Trogdor + Snout Fire Vector for All 10 Scenes)
// ============================================================================

#[derive(Debug, Clone, Copy)]
struct ScenePose {
    hero_cx_uv: f32,
    hero_cy_uv: f32,
    hero_w_h: f32,
    hero_h_h: f32,
    rot_rad: f32,
    scale_x: f32,
    scale_y: f32,
    hero_alpha: f32,
    hero_flip: bool,
    snout_uv: (f32, f32),
    aim_dir: (f32, f32), // unit vector in screen space (+x right, +y down)
    jet_power: f32,
    jet_speed: f32,
    jet_radius: f32,
    warmup_secs: f32,
    shockwave: f32,
    flex_accent: f32,
    ember_alpha: f32,
    veil_alpha: f32,
    fire_boost: f32,
    global_fade: f32,
}

fn norm2(x: f32, y: f32) -> (f32, f32) {
    let l = x.hypot(y).max(1e-5);
    (x / l, y / l)
}

fn scene_pose(kind: CelebrationKind, t: f32, dur: f32, w: f32, h: f32) -> ScenePose {
    let w = w.max(1.0);
    let h = h.max(1.0);
    let dur = dur.max(0.4);
    let p = clamp01(t / dur);

    // Smooth entry & outro envelopes shared cleanly across all 10 scenes
    let enter = ease_out_cubic(clamp01(p / 0.14));
    let exit_fade = 1.0 - smoothstep(0.84, 1.0, p);
    let hero_alpha =
        (smoothstep(0.02, 0.12, p) * (1.0 - smoothstep(0.88, 0.99, p))).clamp(0.0, 1.0);
    let ember_alpha = (smoothstep(0.08, 0.22, p) * exit_fade).clamp(0.0, 1.0);

    let cx_uv: f32;
    let cy_uv: f32;
    let height_frac: f32;
    let rot_deg: f32;
    let mut sx = 1.0f32;
    let mut sy = 1.0f32;
    let mut flip = false;
    let aim: (f32, f32);
    let jet_power: f32;
    let jet_speed: f32;
    let jet_radius: f32;
    let warmup_secs: f32;
    let mut shockwave = 0.0f32;
    let mut flex_accent = 0.0f32;
    let mut veil_alpha = 0.0f32;
    let fire_boost: f32;

    match kind {
        CelebrationKind::ThatchedRoofCottages => {
            // Swoop high right-to-left roasting the 7 thatched-roof AI token cottages below!
            veil_alpha = (enter * exit_fade * 0.72).clamp(0.0, 0.78);
            let swoop = smoothstep(0.04, 0.86, p);
            cx_uv = 0.90 - 0.16 * swoop + (1.0 - enter) * 0.12;
            cy_uv = 0.29 + (t * 2.8).sin() * 0.018;
            height_frac = 0.46;
            let blast = smoothstep(0.08, 0.20, p) * (1.0 - smoothstep(0.76, 0.90, p));
            rot_deg = -11.0 + 4.0 * swoop + (t * 28.0).sin() * 1.3 * blast;
            sx = 1.0 + 0.03 * blast;
            sy = 1.0 - 0.02 * blast;
            // Sweep sleek dragon flamethrower across the cottage rooftops without burying the walls!
            let sweep_y = 0.34 - 0.10 * (t * 2.1).sin().abs();
            aim = norm2(-0.93, sweep_y);
            jet_power = 0.96 * blast;
            jet_speed = 355.0;
            jet_radius = 0.021;
            warmup_secs = 0.62;
            shockwave = if (0.12..=0.34).contains(&p) {
                (p - 0.12) / 0.22
            } else {
                0.0
            };
            fire_boost = 1.04;
        }
        CelebrationKind::PersonalBest => {
            // Olympic PR Lift: coiled dip on the lifting platform -> explosive overhead lockout ->
            // wild celebratory dragon-fire spray everywhere -> 3 white judges' lights ("GOOD LIFT!").
            veil_alpha = (enter * exit_fade * 0.72).clamp(0.0, 0.78);
            let drive = ease_out_back(clamp01((p - 0.04) / 0.22));
            let blast = smoothstep(0.14, 0.24, p) * (1.0 - smoothstep(0.80, 0.94, p));
            let tremor = ((t * 48.0).sin() * 0.0022)
                * smoothstep(0.12, 0.30, p)
                * (1.0 - smoothstep(0.55, 0.85, p));
            cx_uv = 0.67 + tremor;
            // Drive up from coiled crouch (0.71) straight into locked-out overhead stand (0.59)
            cy_uv = 0.71 - 0.12 * drive - 0.008 * (t * 4.2).sin() * blast;
            height_frac = 0.54;
            rot_deg = -2.5 + 3.2 * (t * 6.5).sin() * blast;
            sx = 1.07 - 0.07 * drive + 0.02 * blast;
            sy = 0.90 + 0.12 * drive + 0.02 * blast;
            // Spit massive theme-colored flames EVERYWHERE across the arena while holding lockout!
            let sweep_y = -0.34 * (t * 4.8).sin() - 0.08;
            aim = norm2(-0.92, sweep_y);
            jet_power = 1.12 * blast;
            jet_speed = 395.0;
            jet_radius = 0.023;
            warmup_secs = 0.72;
            shockwave = if (0.18..=0.44).contains(&p) {
                (p - 0.18) / 0.26
            } else {
                0.0
            };
            flex_accent = smoothstep(0.22, 0.36, p) * (1.0 - smoothstep(0.84, 0.94, p));
            fire_boost = 1.12;
        }
        CelebrationKind::PlasmaOverdrive => {
            // 5M+ DRAGON INFERNO: huge Trogdor lunging on the right blasting a volcanic white-gold firestorm!
            veil_alpha = (enter * exit_fade * 0.78).clamp(0.0, 0.82);
            let lunge = ease_out_back(clamp01(p / 0.18));
            let blast = smoothstep(0.06, 0.16, p) * (1.0 - smoothstep(0.78, 0.94, p));
            let shake_x = ((t * 53.0).sin() * 0.004 + (t * 81.0).sin() * 0.002) * blast;
            let shake_y = (t * 61.0).cos() * 0.003 * blast;
            cx_uv = 0.81 + (1.0 - lunge) * 0.17 + shake_x;
            cy_uv = 0.53 + shake_y;
            height_frac = 0.70;
            rot_deg = -5.0 + (t * 39.0).sin() * 1.8 * blast;
            sx = 1.05 + 0.03 * blast;
            sy = 0.97 - 0.02 * blast;
            let sweep_y = 0.10 + 0.12 * (t * 2.6).sin();
            aim = norm2(-0.98, sweep_y);
            jet_power = 1.24 * blast;
            jet_speed = 430.0;
            jet_radius = 0.028;
            warmup_secs = 0.84;
            shockwave = if (0.10..=0.38).contains(&p) {
                (p - 0.10) / 0.28
            } else if (0.44..=0.72).contains(&p) {
                (p - 0.44) / 0.28
            } else {
                0.0
            };
            flex_accent = smoothstep(0.62, 0.72, p) * (1.0 - smoothstep(0.84, 0.94, p));
            fire_boost = 1.18;
        }
        CelebrationKind::PhoenixRebirth => {
            // Dragon Reborn: Trogdor rises powerfully out of a glowing medieval ember-bed hearth!
            veil_alpha = (enter * exit_fade * 0.72).clamp(0.0, 0.78);
            let rise = ease_out_cubic(clamp01(p / 0.34));
            let blast = smoothstep(0.10, 0.24, p) * (1.0 - smoothstep(0.76, 0.92, p));
            cx_uv = 0.76 + (t * 2.6).sin() * 0.008;
            cy_uv = 0.68 - 0.18 * rise + (t * 4.0).sin() * 0.010;
            height_frac = 0.58;
            rot_deg = 8.0 - 2.0 * rise + (t * 29.0).sin() * 1.3 * blast;
            sx = 1.0 + 0.03 * rise;
            sy = 0.96 + 0.07 * rise;
            // Sweep leftward across the re-forging 100% READY tokens (clear of top-left HUD)!
            aim = norm2(-0.94, -0.22);
            jet_power = 0.98 * blast;
            jet_speed = 355.0;
            jet_radius = 0.021;
            warmup_secs = 0.62;
            shockwave = if (0.18..=0.52).contains(&p) {
                (p - 0.18) / 0.34
            } else {
                0.0
            };
            flex_accent = smoothstep(0.32, 0.46, p) * (1.0 - smoothstep(0.80, 0.92, p));
            fire_boost = 1.05;
        }
        CelebrationKind::IgnitionRelay => {
            // Non-blocking lower band: Trogdor FLIPPED RIGHT flying left-to-right between castle towers!
            flip = true;
            let glide = smoothstep(0.04, 0.88, p);
            let blast = smoothstep(0.06, 0.18, p) * (1.0 - smoothstep(0.78, 0.94, p));
            cx_uv = 0.24 + 0.24 * glide;
            cy_uv = 0.56 - 0.03 * (glide * std::f32::consts::PI).sin();
            height_frac = 0.34;
            rot_deg = 7.0 + (t * 18.0).sin() * 1.2;
            sx = 1.03;
            sy = 0.97;
            // Sleek curling dragon-fire jet straight to the right castle tower's rooftop brazier!
            aim = norm2(0.98, 0.08);
            jet_power = 0.86 * blast;
            jet_speed = 310.0;
            jet_radius = 0.015;
            warmup_secs = 0.42;
            fire_boost = 1.04;
        }
        CelebrationKind::RunwayIgnition => {
            // Non-blocking lower band: Trogdor glides right-to-left along the castle parapet lighting 7 braziers!
            let glide = smoothstep(0.04, 0.88, p);
            let blast = smoothstep(0.06, 0.18, p) * (1.0 - smoothstep(0.78, 0.94, p));
            cx_uv = 0.82 - 0.36 * glide;
            cy_uv = 0.48 + (t * 4.8).sin() * 0.012;
            height_frac = 0.34;
            rot_deg = -10.0 + (t * 22.0).sin() * 1.4;
            aim = norm2(-0.84, 0.54);
            jet_power = 0.84 * blast;
            jet_speed = 295.0;
            jet_radius = 0.015;
            warmup_secs = 0.40;
            fire_boost = 1.04;
        }
        CelebrationKind::ForgeGlint => {
            // Non-blocking lower-right (above pill): Trogdor perches proudly puffing fire across his gold hoard!
            let hop = ease_out_back(clamp01(p / 0.22));
            let blast = smoothstep(0.08, 0.20, p) * (1.0 - smoothstep(0.76, 0.92, p));
            cx_uv = 0.84 + (1.0 - hop) * 0.10;
            cy_uv = 0.55 - 0.012 * (t * 4.2).sin();
            height_frac = 0.38;
            rot_deg = -6.0 + (t * 20.0).sin() * 1.2 * blast;
            // Crisp flame jet skimming across the top of the gold treasure hoard!
            aim = norm2(-0.92, 0.28);
            jet_power = 0.80 * blast;
            jet_speed = 265.0;
            jet_radius = 0.014;
            warmup_secs = 0.36;
            flex_accent = smoothstep(0.30, 0.46, p) * (1.0 - smoothstep(0.76, 0.90, p)) * 0.75;
            fire_boost = 1.05;
        }
        CelebrationKind::StreakUpgrade => {
            // Non-blocking lower-right (above pill): Trogdor guards medieval heraldic shield with roaring flame!
            let hop = ease_out_back(clamp01(p / 0.22));
            let blast = smoothstep(0.08, 0.20, p) * (1.0 - smoothstep(0.78, 0.92, p));
            cx_uv = 0.84 + (1.0 - hop) * 0.10;
            cy_uv = 0.57 - 0.010 * (t * 3.6).sin();
            height_frac = 0.38;
            rot_deg = 4.0 + (t * 24.0).sin() * 1.3 * blast;
            // Sleek flame plume curving right above the heraldic shield (well below top navbar)!
            aim = norm2(-0.95, -0.18);
            jet_power = 0.82 * blast;
            jet_speed = 265.0;
            jet_radius = 0.014;
            warmup_secs = 0.38;
            flex_accent = smoothstep(0.25, 0.40, p) * (1.0 - smoothstep(0.76, 0.90, p));
            fire_boost = 1.05;
        }
        CelebrationKind::ThermalConvection => {
            // Non-blocking lower-right (above pill): Trogdor crouches by hearth grate breathing fire INTO the coals!
            let hop = ease_out_back(clamp01(p / 0.22));
            let blast = smoothstep(0.08, 0.20, p) * (1.0 - smoothstep(0.78, 0.92, p));
            cx_uv = 0.84 + (1.0 - hop) * 0.10;
            cy_uv = 0.58 + 0.010 * (t * 5.0).sin();
            height_frac = 0.36;
            rot_deg = -7.0 + (t * 24.0).sin() * 1.3 * blast;
            // Breathe directly down-left into the wrought-iron hearth grate, stoking the roaring updraft!
            aim = norm2(-0.82, 0.56);
            jet_power = 0.80 * blast;
            jet_speed = 245.0;
            jet_radius = 0.014;
            warmup_secs = 0.36;
            fire_boost = 1.05;
        }
        CelebrationKind::CooldownSteam => {
            // Non-blocking lower-right (above pill): Trogdor blasts sharp flame burst onto blacksmith anvil!
            let hop = ease_out_back(clamp01(p / 0.20));
            let blast = smoothstep(0.06, 0.18, p) * (1.0 - smoothstep(0.76, 0.92, p));
            cx_uv = 0.84 + (1.0 - hop) * 0.10;
            cy_uv = 0.55 + (t * 34.0).sin() * 0.002 * blast;
            height_frac = 0.38;
            rot_deg = -8.0 + (t * 28.0).sin() * 1.3 * blast;
            aim = norm2(-0.88, 0.44);
            jet_power = 0.82 * blast;
            jet_speed = 260.0;
            jet_radius = 0.014;
            warmup_secs = 0.36;
            shockwave = if (0.16..=0.48).contains(&p) {
                (p - 0.16) / 0.32
            } else {
                0.0
            };
            fire_boost = 1.06;
        }
    }

    let sprite_h = (h * height_frac).clamp(180.0, 660.0);
    let sprite_w = sprite_h * HERO_ASPECT;
    let hero_x = cx_uv * w;
    let hero_y = cy_uv * h;
    let rot_rad = rot_deg.to_radians();

    let local_x_raw = (SNOUT_ANCHOR_UV.0 - BODY_PIVOT_UV.0) * sprite_w * sx;
    let local_x = if flip { -local_x_raw } else { local_x_raw };
    let local_y = (SNOUT_ANCHOR_UV.1 - BODY_PIVOT_UV.1) * sprite_h * sy;
    let cr = rot_rad.cos();
    let sr = rot_rad.sin();
    let snout_x = hero_x + local_x * cr - local_y * sr;
    let snout_y = hero_y + local_x * sr + local_y * cr;

    ScenePose {
        hero_cx_uv: cx_uv,
        hero_cy_uv: cy_uv,
        hero_w_h: sprite_w / h,
        hero_h_h: sprite_h / h,
        rot_rad,
        scale_x: sx,
        scale_y: sy,
        hero_alpha,
        hero_flip: flip,
        snout_uv: (
            (snout_x / w).clamp(0.02, 0.98),
            (snout_y / h).clamp(0.02, 0.98),
        ),
        aim_dir: aim,
        jet_power,
        jet_speed,
        jet_radius,
        warmup_secs,
        shockwave,
        flex_accent,
        ember_alpha,
        veil_alpha,
        fire_boost,
        global_fade: exit_fade,
    }
}

fn scene_step_input(kind: CelebrationKind, t: f32, dur: f32, w: f32, h: f32) -> StepInput {
    let pose = scene_pose(kind, t, dur, w, h);
    // FluidSim coordinates have +y UP, while screen UV has +y DOWN!
    StepInput {
        dt: CELEB_FIXED_DT,
        time: t,
        intensity: pose.jet_power,
        emitter_x: pose.snout_uv.0,
        emitter_y: (1.0 - pose.snout_uv.1).clamp(0.02, 0.98),
        dir_x: pose.aim_dir.0,
        dir_y: -pose.aim_dir.1,
        jet_speed: pose.jet_speed,
        jet_radius: pose.jet_radius,
        shockwave: pose.shockwave,
        stick: StickInput::default(),
        wind: Wind3D::CALM,
    }
}

// ============================================================================
// GPU / WGSL Milestone Canvas Shader (FluidSim + Hero Trogdor + Medieval Scenes)
// ============================================================================

fn theme_mode(theme: DesktopTheme) -> u32 {
    match theme {
        DesktopTheme::Graphite => 0,
        DesktopTheme::Midnight => 1,
        DesktopTheme::Paper => 2,
        DesktopTheme::DreSynth => 3,
        DesktopTheme::Pedurple => 4,
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct CelebrationUniform {
    // 0..16
    kind: u32,
    theme_mode: u32,
    is_srgb: u32,
    is_static: u32,
    // 16..32
    time: f32,
    duration: f32,
    width: f32,
    height: f32,
    // 32..48
    hero_cx: f32,
    hero_cy: f32,
    hero_w: f32,
    hero_h: f32,
    // 48..64
    hero_rot: f32,
    hero_sx: f32,
    hero_sy: f32,
    hero_alpha: f32,
    // 64..80
    hero_flip: f32,
    snout_x: f32,
    snout_y: f32,
    jet_power: f32,
    // 80..96
    aim_dir_x: f32,
    aim_dir_y: f32,
    shockwave: f32,
    flex_accent: f32,
    // 96..112
    ember_alpha: f32,
    veil_alpha: f32,
    fire_boost: f32,
    global_fade: f32,
    // 112..128
    veil_rgb: [f32; 4],
    // 128..144
    silhouette_rgb: [f32; 4],
}

#[derive(Debug, Clone, Copy)]
struct CelebrationShader {
    kind: CelebrationKind,
    theme: DesktopTheme,
    time: f32,
    duration: f32,
    generation: u64,
    frozen: bool,
}

impl<M> shader::Program<M> for CelebrationShader {
    type State = ();
    type Primitive = Self;

    fn draw(&self, _: &(), _: mouse::Cursor, _: Rectangle) -> Self {
        *self
    }
}

struct CelebrationPipeline {
    sim: FluidSim,
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    binds: [wgpu::BindGroup; 2],
    is_srgb: bool,
    draw_active: bool,
    last_gen: Option<u64>,
    last_kind: Option<CelebrationKind>,
    last_time: Option<f32>,
    sim_accum: f32,
    frozen_latch: Option<(u64, u32, u32)>,
}

impl shader::Pipeline for CelebrationPipeline {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let mut sim = FluidSim::new(
            device,
            SimConfig::FLAMETHROWER,
            "Trogdor Celebration FluidSim",
        );
        sim.clear(device, queue);

        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Trogdor milestone celebrations (Hero + FluidSim)"),
            source: wgpu::ShaderSource::Wgsl(CELEBRATION_WGSL.into()),
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Celebration Uniform"),
            size: std::mem::size_of::<CelebrationUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Decode & upload high-res transparent Trogdor sprite ONCE into GPU texture.
        let (tw, th, pixels) = icon::decode(icon::HERO_SPLASH);
        let tex_size = wgpu::Extent3d {
            width: tw,
            height: th,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Trogdor Celebration Hero Sprite"),
            size: tex_size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * tw),
                rows_per_image: Some(th),
            },
            tex_size,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Trogdor Celebration Hero Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let fluid_views = sim.scalar_views();
        let binds = std::array::from_fn(|i| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(fluid_views[i]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::Sampler(sim.sampler()),
                    },
                ],
            })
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
            sim,
            pipeline,
            uniform,
            binds,
            is_srgb: format.is_srgb(),
            draw_active: false,
            last_gen: None,
            last_kind: None,
            last_time: None,
            sim_accum: 0.0,
            frozen_latch: None,
        }
    }
}

impl shader::Primitive for CelebrationShader {
    type Pipeline = CelebrationPipeline;

    fn prepare(
        &self,
        pipeline: &mut CelebrationPipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &shader::Viewport,
    ) {
        let valid = bounds.width.is_finite()
            && bounds.height.is_finite()
            && bounds.width >= 2.0
            && bounds.height >= 2.0
            && self.time.is_finite();
        pipeline.draw_active = valid;
        if !valid {
            return;
        }

        let dur = if self.duration.is_finite() && self.duration > 0.1 {
            self.duration.clamp(0.1, 60.0)
        } else {
            self.kind.duration(false).as_secs_f32()
        };
        let t = self.time.clamp(0.0, dur);

        if pipeline.last_gen != Some(self.generation) || pipeline.last_kind != Some(self.kind) {
            pipeline.sim.clear(device, queue);
            pipeline.last_gen = Some(self.generation);
            pipeline.last_kind = Some(self.kind);
            pipeline.last_time = None;
            pipeline.sim_accum = 0.0;
            pipeline.frozen_latch = None;
        }

        if self.frozen {
            let key = (self.generation, self.kind.index() as u32, t.to_bits());
            if pipeline.frozen_latch != Some(key) {
                pipeline.sim.clear(device, queue);
                let target_pose = scene_pose(self.kind, t, dur, bounds.width, bounds.height);
                let start_t = (t - target_pose.warmup_secs).max(0.04);
                if t > start_t {
                    let steps = (((t - start_t) / CELEB_FIXED_DT).ceil() as u32)
                        .clamp(1, CELEB_MAX_WARMUP_STEPS);
                    let dt_span = (t - start_t) / steps as f32;
                    for k in 0..steps {
                        let st = start_t + (k as f32 + 1.0) * dt_span;
                        pipeline.sim.step(
                            device,
                            queue,
                            scene_step_input(self.kind, st, dur, bounds.width, bounds.height),
                        );
                    }
                }
                pipeline.frozen_latch = Some(key);
                pipeline.last_time = Some(t);
                pipeline.sim_accum = 0.0;
            }
        } else {
            pipeline.frozen_latch = None;
            if let Some(prev) = pipeline.last_time {
                let raw_dt = (t - prev).max(0.0);
                pipeline.last_time = Some(t);
                let (steps, rem) = super::flame::advance_fixed_timestep(
                    pipeline.sim_accum,
                    raw_dt,
                    CELEB_FIXED_DT,
                    2,
                );
                pipeline.sim_accum = rem;
                if steps > 0 {
                    let base_t = (t - rem - (steps as f32) * CELEB_FIXED_DT).max(0.0);
                    for k in 0..steps {
                        let st = (base_t + (k as f32 + 1.0) * CELEB_FIXED_DT).clamp(0.0, dur);
                        pipeline.sim.step(
                            device,
                            queue,
                            scene_step_input(self.kind, st, dur, bounds.width, bounds.height),
                        );
                    }
                }
            } else {
                pipeline.sim.step(
                    device,
                    queue,
                    scene_step_input(self.kind, t, dur, bounds.width, bounds.height),
                );
                pipeline.last_time = Some(t);
                pipeline.sim_accum = 0.0;
            }
        }

        let pose = scene_pose(self.kind, t, dur, bounds.width, bounds.height);
        let pal = palette(self.theme);
        let scale = if viewport.scale_factor().is_finite() && viewport.scale_factor() > 0.0 {
            viewport.scale_factor().clamp(0.5, 8.0)
        } else {
            1.0
        };
        let u = CelebrationUniform {
            kind: self.kind.index() as u32,
            theme_mode: theme_mode(self.theme),
            is_srgb: u32::from(pipeline.is_srgb),
            is_static: u32::from(self.frozen),
            time: t,
            duration: dur,
            width: (bounds.width * scale).clamp(1.0, 16384.0),
            height: (bounds.height * scale).clamp(1.0, 16384.0),
            hero_cx: pose.hero_cx_uv,
            hero_cy: pose.hero_cy_uv,
            hero_w: pose.hero_w_h,
            hero_h: pose.hero_h_h,
            hero_rot: pose.rot_rad,
            hero_sx: pose.scale_x,
            hero_sy: pose.scale_y,
            hero_alpha: pose.hero_alpha,
            hero_flip: if pose.hero_flip { 1.0 } else { 0.0 },
            snout_x: pose.snout_uv.0,
            snout_y: pose.snout_uv.1,
            jet_power: pose.jet_power,
            aim_dir_x: pose.aim_dir.0,
            aim_dir_y: pose.aim_dir.1,
            shockwave: pose.shockwave,
            flex_accent: pose.flex_accent,
            ember_alpha: pose.ember_alpha,
            veil_alpha: pose.veil_alpha,
            fire_boost: pose.fire_boost,
            global_fade: pose.global_fade,
            veil_rgb: color_vec(pal.veil, pipeline.is_srgb),
            silhouette_rgb: color_vec(pal.silhouette, pipeline.is_srgb),
        };
        queue.write_buffer(&pipeline.uniform, 0, bytemuck::bytes_of(&u));
    }

    fn draw(&self, pipeline: &CelebrationPipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        if !pipeline.draw_active {
            return false;
        }
        pass.set_pipeline(&pipeline.pipeline);
        pass.set_bind_group(0, &pipeline.binds[pipeline.sim.scalar_index()], &[]);
        pass.draw(0..3, 0..1);
        true
    }
}

// ============================================================================
// Medieval AI Token Lore Widget (All 10 Scenes — Modeled on TokenSwarmWidget)
// ============================================================================

#[derive(Debug, Clone, Copy)]
enum TokenBehavior {
    /// Intact -> panic jitter + comic speech tag -> white-hot flash -> charred cinder + ember cracks -> ash flakes.
    Burninate { t_hit: f32 },
    /// Surges upward through flames with glowing golden-amber border & optional callout.
    SurgeUp { delay: f32, speed: f32 },
    /// Charred exhausted pill lifts off coals and re-forges mid-air into a gleaming golden ready label!
    Reborn {
        old_label: &'static str,
        t_forge: f32,
    },
    /// Glides horizontally in formation along Trogdor's flight wake.
    RelayScroll { phase: f32 },
    /// Medieval cottage timber signboard or wrought-iron castle brazier banner.
    Banner { t_lit: f32 },
    /// Gleaming golden-bordered coin bouncing above the dragon's treasure hoard.
    HoardCoin { phase: f32 },
    /// Charred iron `429` shackle shattering with glowing orange fracture cracks & flying shards.
    Shatter429 { t_crack: f32 },
}

#[derive(Debug, Clone, Copy)]
struct SceneToken {
    label: &'static str,
    nx: f32,
    ny: f32,
    depth: u8,
    phase: f32,
    callout: Option<&'static str>,
    behavior: TokenBehavior,
}

const COTTAGE_SIGNS: [SceneToken; 7] = [
    SceneToken {
        label: "CTX HUT",
        nx: 0.08,
        ny: 0.875,
        depth: 1,
        phase: 0.1,
        callout: None,
        behavior: TokenBehavior::Banner { t_lit: 0.62 },
    },
    SceneToken {
        label: "PROMPT INN",
        nx: 0.20,
        ny: 0.885,
        depth: 1,
        phase: 0.4,
        callout: None,
        behavior: TokenBehavior::Banner { t_lit: 0.52 },
    },
    SceneToken {
        label: "DIFF BARN",
        nx: 0.32,
        ny: 0.875,
        depth: 1,
        phase: 0.7,
        callout: None,
        behavior: TokenBehavior::Banner { t_lit: 0.42 },
    },
    SceneToken {
        label: "TOOL MILL",
        nx: 0.44,
        ny: 0.885,
        depth: 1,
        phase: 1.0,
        callout: None,
        behavior: TokenBehavior::Banner { t_lit: 0.32 },
    },
    SceneToken {
        label: "JSON KEEP",
        nx: 0.56,
        ny: 0.875,
        depth: 1,
        phase: 1.3,
        callout: None,
        behavior: TokenBehavior::Banner { t_lit: 0.24 },
    },
    SceneToken {
        label: "EMBED SHED",
        nx: 0.68,
        ny: 0.885,
        depth: 1,
        phase: 1.6,
        callout: None,
        behavior: TokenBehavior::Banner { t_lit: 0.16 },
    },
    SceneToken {
        label: "TOKEN HALL",
        nx: 0.80,
        ny: 0.875,
        depth: 1,
        phase: 1.9,
        callout: None,
        behavior: TokenBehavior::Banner { t_lit: 0.10 },
    },
];

const COTTAGE_TOKENS: [SceneToken; 14] = [
    SceneToken {
        label: "tok",
        nx: 0.12,
        ny: 0.64,
        depth: 2,
        phase: 0.3,
        callout: Some("MY THATCH!"),
        behavior: TokenBehavior::Burninate { t_hit: 2.40 },
    },
    SceneToken {
        label: "0x1F",
        nx: 0.19,
        ny: 0.56,
        depth: 1,
        phase: 1.1,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 2.25 },
    },
    SceneToken {
        label: "ctx",
        nx: 0.27,
        ny: 0.66,
        depth: 2,
        phase: 1.9,
        callout: Some("1B TOKENS!"),
        behavior: TokenBehavior::Burninate { t_hit: 2.15 },
    },
    SceneToken {
        label: "prompt",
        nx: 0.35,
        ny: 0.52,
        depth: 1,
        phase: 2.5,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 2.02 },
    },
    SceneToken {
        label: "diff",
        nx: 0.43,
        ny: 0.63,
        depth: 2,
        phase: 3.2,
        callout: Some("CRISPED!"),
        behavior: TokenBehavior::Burninate { t_hit: 1.88 },
    },
    SceneToken {
        label: "json",
        nx: 0.50,
        ny: 0.54,
        depth: 1,
        phase: 3.9,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 1.72 },
    },
    SceneToken {
        label: "tool",
        nx: 0.57,
        ny: 0.65,
        depth: 2,
        phase: 4.5,
        callout: Some("BURNINATION!"),
        behavior: TokenBehavior::Burninate { t_hit: 1.56 },
    },
    SceneToken {
        label: "embed",
        nx: 0.24,
        ny: 0.46,
        depth: 0,
        phase: 5.1,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 2.52 },
    },
    SceneToken {
        label: "agent",
        nx: 0.39,
        ny: 0.44,
        depth: 0,
        phase: 5.8,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 2.34 },
    },
    SceneToken {
        label: "cache",
        nx: 0.14,
        ny: 0.72,
        depth: 1,
        phase: 0.8,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 2.60 },
    },
    SceneToken {
        label: "0xA4",
        nx: 0.31,
        ny: 0.73,
        depth: 0,
        phase: 2.2,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 2.08 },
    },
    SceneToken {
        label: "stream",
        nx: 0.47,
        ny: 0.72,
        depth: 1,
        phase: 3.4,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 1.80 },
    },
    SceneToken {
        label: "chunk",
        nx: 0.63,
        ny: 0.58,
        depth: 0,
        phase: 4.2,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 1.48 },
    },
    SceneToken {
        label: "tokens",
        nx: 0.09,
        ny: 0.52,
        depth: 1,
        phase: 5.5,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 2.75 },
    },
];

const PERSONAL_BEST_TOKENS: [SceneToken; 10] = [
    // Anchored directly above the lower-left 3-White-Lights Olympic Referee Board — snaps ON with Judge 3!
    SceneToken {
        label: "3 WHITE LIGHTS",
        nx: 0.22,
        ny: 0.725,
        depth: 2,
        phase: 0.2,
        callout: Some("GOOD LIFT!"),
        behavior: TokenBehavior::Banner { t_lit: 0.56 },
    },
    SceneToken {
        label: "1M+ PR",
        nx: 0.42,
        ny: 0.60,
        depth: 2,
        phase: 1.0,
        callout: Some("NEW PR!"),
        behavior: TokenBehavior::SurgeUp {
            delay: 0.18,
            speed: 44.0,
        },
    },
    SceneToken {
        label: "LOCKOUT",
        nx: 0.89,
        ny: 0.56,
        depth: 2,
        phase: 1.8,
        callout: None,
        behavior: TokenBehavior::SurgeUp {
            delay: 0.22,
            speed: 40.0,
        },
    },
    SceneToken {
        label: "500K",
        nx: 0.12,
        ny: 0.58,
        depth: 1,
        phase: 2.5,
        callout: None,
        behavior: TokenBehavior::SurgeUp {
            delay: 0.24,
            speed: 36.0,
        },
    },
    SceneToken {
        label: "PEAK",
        nx: 0.47,
        ny: 0.70,
        depth: 2,
        phase: 3.1,
        callout: None,
        behavior: TokenBehavior::SurgeUp {
            delay: 0.20,
            speed: 42.0,
        },
    },
    SceneToken {
        label: "tok/m",
        nx: 0.29,
        ny: 0.62,
        depth: 1,
        phase: 3.8,
        callout: None,
        behavior: TokenBehavior::SurgeUp {
            delay: 0.26,
            speed: 34.0,
        },
    },
    SceneToken {
        label: "ctx",
        nx: 0.17,
        ny: 0.48,
        depth: 0,
        phase: 4.4,
        callout: None,
        behavior: TokenBehavior::SurgeUp {
            delay: 0.30,
            speed: 30.0,
        },
    },
    SceneToken {
        label: "prompt",
        nx: 0.37,
        ny: 0.48,
        depth: 1,
        phase: 5.0,
        callout: None,
        behavior: TokenBehavior::SurgeUp {
            delay: 0.28,
            speed: 32.0,
        },
    },
    SceneToken {
        label: "burst",
        nx: 0.86,
        ny: 0.70,
        depth: 1,
        phase: 5.6,
        callout: None,
        behavior: TokenBehavior::SurgeUp {
            delay: 0.25,
            speed: 36.0,
        },
    },
    SceneToken {
        label: "0xPR",
        nx: 0.09,
        ny: 0.40,
        depth: 0,
        phase: 0.7,
        callout: None,
        behavior: TokenBehavior::SurgeUp {
            delay: 0.32,
            speed: 28.0,
        },
    },
];

const INFERNO_TOKENS: [SceneToken; 18] = [
    SceneToken {
        label: "5M+",
        nx: 0.16,
        ny: 0.46,
        depth: 2,
        phase: 0.3,
        callout: Some("5M INFERNO!"),
        behavior: TokenBehavior::Burninate { t_hit: 2.35 },
    },
    SceneToken {
        label: "INFERNO",
        nx: 0.30,
        ny: 0.54,
        depth: 2,
        phase: 1.0,
        callout: Some("MELTED!"),
        behavior: TokenBehavior::Burninate { t_hit: 2.02 },
    },
    SceneToken {
        label: "tok/m",
        nx: 0.44,
        ny: 0.45,
        depth: 2,
        phase: 1.7,
        callout: Some("TOO HOT!"),
        behavior: TokenBehavior::Burninate { t_hit: 1.82 },
    },
    SceneToken {
        label: "ctx",
        nx: 0.22,
        ny: 0.62,
        depth: 1,
        phase: 2.3,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 2.20 },
    },
    SceneToken {
        label: "prompt",
        nx: 0.36,
        ny: 0.66,
        depth: 2,
        phase: 2.9,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 1.94 },
    },
    SceneToken {
        label: "json",
        nx: 0.49,
        ny: 0.59,
        depth: 1,
        phase: 3.5,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 1.70 },
    },
    SceneToken {
        label: "diff",
        nx: 0.12,
        ny: 0.58,
        depth: 1,
        phase: 4.1,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 2.55 },
    },
    SceneToken {
        label: "tool",
        nx: 0.26,
        ny: 0.40,
        depth: 0,
        phase: 4.7,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 2.18 },
    },
    SceneToken {
        label: "embed",
        nx: 0.41,
        ny: 0.36,
        depth: 1,
        phase: 5.2,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 1.90 },
    },
    SceneToken {
        label: "agent",
        nx: 0.55,
        ny: 0.48,
        depth: 2,
        phase: 0.6,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 1.54 },
    },
    SceneToken {
        label: "0xFF",
        nx: 0.19,
        ny: 0.74,
        depth: 1,
        phase: 1.4,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 2.42 },
    },
    SceneToken {
        label: "cache",
        nx: 0.33,
        ny: 0.76,
        depth: 0,
        phase: 2.1,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 2.08 },
    },
    SceneToken {
        label: "batch",
        nx: 0.48,
        ny: 0.73,
        depth: 1,
        phase: 2.8,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 1.78 },
    },
    SceneToken {
        label: "stream",
        nx: 0.58,
        ny: 0.64,
        depth: 1,
        phase: 3.6,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 1.44 },
    },
    SceneToken {
        label: "router",
        nx: 0.11,
        ny: 0.68,
        depth: 0,
        phase: 4.4,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 2.66 },
    },
    SceneToken {
        label: "burst",
        nx: 0.39,
        ny: 0.52,
        depth: 0,
        phase: 5.0,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 1.98 },
    },
    SceneToken {
        label: "max",
        nx: 0.53,
        ny: 0.37,
        depth: 0,
        phase: 5.7,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 1.62 },
    },
    SceneToken {
        label: "fire",
        nx: 0.25,
        ny: 0.51,
        depth: 1,
        phase: 0.9,
        callout: None,
        behavior: TokenBehavior::Burninate { t_hit: 2.26 },
    },
];

const REBORN_TOKENS: [SceneToken; 10] = [
    SceneToken {
        label: "READY",
        nx: 0.18,
        ny: 0.66,
        depth: 2,
        phase: 0.4,
        callout: Some("REBORN!"),
        behavior: TokenBehavior::Reborn {
            old_label: "100% USED",
            t_forge: 1.15,
        },
    },
    SceneToken {
        label: "100%",
        nx: 0.32,
        ny: 0.56,
        depth: 2,
        phase: 1.2,
        callout: Some("100% READY!"),
        behavior: TokenBehavior::Reborn {
            old_label: "EXHAUSTED",
            t_forge: 1.05,
        },
    },
    SceneToken {
        label: "FRESH CTX",
        nx: 0.46,
        ny: 0.63,
        depth: 2,
        phase: 2.0,
        callout: None,
        behavior: TokenBehavior::Reborn {
            old_label: "5h LIMIT",
            t_forge: 1.25,
        },
    },
    SceneToken {
        label: "TOK",
        nx: 0.25,
        ny: 0.74,
        depth: 1,
        phase: 2.8,
        callout: None,
        behavior: TokenBehavior::Reborn {
            old_label: "WEEKLY",
            t_forge: 1.35,
        },
    },
    SceneToken {
        label: "HEADROOM",
        nx: 0.40,
        ny: 0.45,
        depth: 1,
        phase: 3.5,
        callout: None,
        behavior: TokenBehavior::Reborn {
            old_label: "0% LEFT",
            t_forge: 1.00,
        },
    },
    SceneToken {
        label: "UNBOUND",
        nx: 0.14,
        ny: 0.52,
        depth: 1,
        phase: 4.1,
        callout: None,
        behavior: TokenBehavior::Reborn {
            old_label: "CAPPED",
            t_forge: 1.45,
        },
    },
    SceneToken {
        label: "IGNITED",
        nx: 0.52,
        ny: 0.50,
        depth: 1,
        phase: 4.8,
        callout: None,
        behavior: TokenBehavior::Reborn {
            old_label: "SPENT",
            t_forge: 0.95,
        },
    },
    SceneToken {
        label: "PROMPT",
        nx: 0.36,
        ny: 0.74,
        depth: 0,
        phase: 5.4,
        callout: None,
        behavior: TokenBehavior::Reborn {
            old_label: "PAUSED",
            t_forge: 1.55,
        },
    },
    SceneToken {
        label: "ROUTE",
        nx: 0.50,
        ny: 0.73,
        depth: 0,
        phase: 0.9,
        callout: None,
        behavior: TokenBehavior::Reborn {
            old_label: "DRAINED",
            t_forge: 1.40,
        },
    },
    SceneToken {
        label: "REBORN",
        nx: 0.23,
        ny: 0.44,
        depth: 1,
        phase: 1.8,
        callout: None,
        behavior: TokenBehavior::Reborn {
            old_label: "ASHES",
            t_forge: 1.20,
        },
    },
];

const RELAY_TOKENS: [SceneToken; 6] = [
    SceneToken {
        label: "ctx",
        nx: 0.14,
        ny: 0.54,
        depth: 2,
        phase: 0.0,
        callout: Some("ROLLOVER!"),
        behavior: TokenBehavior::RelayScroll { phase: 0.0 },
    },
    SceneToken {
        label: "handoff",
        nx: 0.15,
        ny: 0.64,
        depth: 2,
        phase: 0.7,
        callout: None,
        behavior: TokenBehavior::RelayScroll { phase: 0.7 },
    },
    SceneToken {
        label: "session",
        nx: 0.18,
        ny: 0.73,
        depth: 1,
        phase: 1.4,
        callout: None,
        behavior: TokenBehavior::RelayScroll { phase: 1.4 },
    },
    SceneToken {
        label: "tok",
        nx: 0.11,
        ny: 0.70,
        depth: 1,
        phase: 2.1,
        callout: None,
        behavior: TokenBehavior::RelayScroll { phase: 2.1 },
    },
    SceneToken {
        label: "memory",
        nx: 0.22,
        ny: 0.80,
        depth: 1,
        phase: 2.8,
        callout: None,
        behavior: TokenBehavior::RelayScroll { phase: 2.8 },
    },
    SceneToken {
        label: "route",
        nx: 0.44,
        ny: 0.77,
        depth: 0,
        phase: 3.5,
        callout: None,
        behavior: TokenBehavior::RelayScroll { phase: 3.5 },
    },
];

const RUNWAY_TOKENS: [SceneToken; 7] = [
    SceneToken {
        label: "CLAUDE",
        nx: 0.08,
        ny: 0.93,
        depth: 2,
        phase: 0.2,
        callout: None,
        behavior: TokenBehavior::Banner { t_lit: 0.66 },
    },
    SceneToken {
        label: "CODEX",
        nx: 0.17,
        ny: 0.93,
        depth: 2,
        phase: 0.6,
        callout: None,
        behavior: TokenBehavior::Banner { t_lit: 0.56 },
    },
    SceneToken {
        label: "AGY",
        nx: 0.26,
        ny: 0.93,
        depth: 2,
        phase: 1.0,
        callout: Some("ALL LIT!"),
        behavior: TokenBehavior::Banner { t_lit: 0.46 },
    },
    SceneToken {
        label: "GROK",
        nx: 0.35,
        ny: 0.93,
        depth: 2,
        phase: 1.4,
        callout: None,
        behavior: TokenBehavior::Banner { t_lit: 0.36 },
    },
    SceneToken {
        label: "GEMINI",
        nx: 0.44,
        ny: 0.93,
        depth: 2,
        phase: 1.8,
        callout: None,
        behavior: TokenBehavior::Banner { t_lit: 0.26 },
    },
    SceneToken {
        label: "TOK",
        nx: 0.53,
        ny: 0.93,
        depth: 2,
        phase: 2.2,
        callout: None,
        behavior: TokenBehavior::Banner { t_lit: 0.18 },
    },
    SceneToken {
        label: "ALL LIT",
        nx: 0.62,
        ny: 0.93,
        depth: 2,
        phase: 2.6,
        callout: None,
        behavior: TokenBehavior::Banner { t_lit: 0.10 },
    },
];

const HOARD_TOKENS: [SceneToken; 6] = [
    SceneToken {
        label: "+1 RESET",
        nx: 0.58,
        ny: 0.59,
        depth: 2,
        phase: 0.2,
        callout: Some("HOARD!"),
        behavior: TokenBehavior::HoardCoin { phase: 0.2 },
    },
    SceneToken {
        label: "GRANT",
        nx: 0.45,
        ny: 0.66,
        depth: 2,
        phase: 1.1,
        callout: None,
        behavior: TokenBehavior::HoardCoin { phase: 1.1 },
    },
    SceneToken {
        label: "TOK",
        nx: 0.70,
        ny: 0.65,
        depth: 2,
        phase: 2.0,
        callout: None,
        behavior: TokenBehavior::HoardCoin { phase: 2.0 },
    },
    SceneToken {
        label: "CTX",
        nx: 0.41,
        ny: 0.77,
        depth: 1,
        phase: 2.9,
        callout: None,
        behavior: TokenBehavior::HoardCoin { phase: 2.9 },
    },
    SceneToken {
        label: "HOARD",
        nx: 0.65,
        ny: 0.55,
        depth: 1,
        phase: 3.7,
        callout: None,
        behavior: TokenBehavior::HoardCoin { phase: 3.7 },
    },
    SceneToken {
        label: "BANKED",
        nx: 0.50,
        ny: 0.56,
        depth: 1,
        phase: 4.5,
        callout: None,
        behavior: TokenBehavior::HoardCoin { phase: 4.5 },
    },
];

const STREAK_TOKENS: [SceneToken; 5] = [
    SceneToken {
        label: "30D REIGN",
        nx: 0.63,
        ny: 0.51,
        depth: 2,
        phase: 0.3,
        callout: Some("REIGN!"),
        behavior: TokenBehavior::Banner { t_lit: 0.18 },
    },
    SceneToken {
        label: "STREAK",
        nx: 0.55,
        ny: 0.60,
        depth: 2,
        phase: 1.1,
        callout: None,
        behavior: TokenBehavior::Banner { t_lit: 0.24 },
    },
    SceneToken {
        label: "TOK",
        nx: 0.71,
        ny: 0.62,
        depth: 1,
        phase: 1.9,
        callout: None,
        behavior: TokenBehavior::Banner { t_lit: 0.20 },
    },
    SceneToken {
        label: "FORGE",
        nx: 0.57,
        ny: 0.70,
        depth: 1,
        phase: 2.7,
        callout: None,
        behavior: TokenBehavior::Banner { t_lit: 0.28 },
    },
    SceneToken {
        label: "HEARTH",
        nx: 0.68,
        ny: 0.71,
        depth: 1,
        phase: 3.4,
        callout: None,
        behavior: TokenBehavior::Banner { t_lit: 0.26 },
    },
];

const DRAFT_TOKENS: [SceneToken; 6] = [
    SceneToken {
        label: "100K+",
        nx: 0.64,
        ny: 0.66,
        depth: 2,
        phase: 0.2,
        callout: Some("STOKED!"),
        behavior: TokenBehavior::SurgeUp {
            delay: 0.06,
            speed: 48.0,
        },
    },
    SceneToken {
        label: "tok/m",
        nx: 0.58,
        ny: 0.72,
        depth: 2,
        phase: 1.1,
        callout: None,
        behavior: TokenBehavior::SurgeUp {
            delay: 0.10,
            speed: 42.0,
        },
    },
    SceneToken {
        label: "burn",
        nx: 0.70,
        ny: 0.70,
        depth: 2,
        phase: 2.0,
        callout: None,
        behavior: TokenBehavior::SurgeUp {
            delay: 0.08,
            speed: 52.0,
        },
    },
    SceneToken {
        label: "ctx",
        nx: 0.61,
        ny: 0.58,
        depth: 1,
        phase: 2.9,
        callout: None,
        behavior: TokenBehavior::SurgeUp {
            delay: 0.12,
            speed: 44.0,
        },
    },
    SceneToken {
        label: "prompt",
        nx: 0.68,
        ny: 0.60,
        depth: 1,
        phase: 3.8,
        callout: None,
        behavior: TokenBehavior::SurgeUp {
            delay: 0.14,
            speed: 40.0,
        },
    },
    SceneToken {
        label: "draft",
        nx: 0.55,
        ny: 0.64,
        depth: 0,
        phase: 4.5,
        callout: None,
        behavior: TokenBehavior::SurgeUp {
            delay: 0.16,
            speed: 36.0,
        },
    },
];

const FORGE_TOKENS: [SceneToken; 5] = [
    SceneToken {
        label: "429",
        nx: 0.64,
        ny: 0.68,
        depth: 2,
        phase: 0.4,
        callout: Some("FORGED!"),
        behavior: TokenBehavior::Shatter429 { t_crack: 0.62 },
    },
    SceneToken {
        label: "READY",
        nx: 0.55,
        ny: 0.62,
        depth: 2,
        phase: 1.3,
        callout: None,
        behavior: TokenBehavior::HoardCoin { phase: 1.3 },
    },
    SceneToken {
        label: "ROUTE",
        nx: 0.71,
        ny: 0.61,
        depth: 2,
        phase: 2.2,
        callout: None,
        behavior: TokenBehavior::HoardCoin { phase: 2.2 },
    },
    SceneToken {
        label: "TOK",
        nx: 0.57,
        ny: 0.75,
        depth: 1,
        phase: 3.1,
        callout: None,
        behavior: TokenBehavior::HoardCoin { phase: 3.1 },
    },
    SceneToken {
        label: "IGNITED",
        nx: 0.69,
        ny: 0.75,
        depth: 1,
        phase: 4.0,
        callout: None,
        behavior: TokenBehavior::HoardCoin { phase: 4.0 },
    },
];

struct MedievalTokenSceneWidget {
    kind: CelebrationKind,
    time: f32,
    duration: f32,
    theme: DesktopTheme,
}

impl<M> Widget<M, iced::Theme, iced::Renderer> for MedievalTokenSceneWidget {
    fn size(&self) -> Size<Length> {
        Size::new(Fill, Fill)
    }

    fn layout(
        &mut self,
        _: &mut Tree,
        _: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut iced::Renderer,
        _: &iced::Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if !bounds.width.is_finite()
            || !bounds.height.is_finite()
            || bounds.width < 2.0
            || bounds.height < 2.0
        {
            return;
        }
        let w = bounds.width;
        let h = bounds.height;
        let dur = self.duration.max(0.4);
        let t = self.time.clamp(0.0, dur);
        let p = clamp01(t / dur);
        let exit_fade = 1.0 - smoothstep(0.84, 0.99, p);
        if exit_fade <= 0.005 {
            return;
        }
        let pal = palette(self.theme);
        let clip = bounds.intersection(viewport).unwrap_or(bounds);

        if self.kind == CelebrationKind::ThatchedRoofCottages {
            draw_token_slice(
                renderer,
                &COTTAGE_SIGNS,
                bounds,
                w,
                h,
                t,
                p,
                exit_fade,
                pal,
                clip,
            );
            draw_token_slice(
                renderer,
                &COTTAGE_TOKENS,
                bounds,
                w,
                h,
                t,
                p,
                exit_fade,
                pal,
                clip,
            );
            return;
        }

        let slice: &[SceneToken] = match self.kind {
            CelebrationKind::ThatchedRoofCottages => &COTTAGE_TOKENS,
            CelebrationKind::PersonalBest => &PERSONAL_BEST_TOKENS,
            CelebrationKind::PlasmaOverdrive => &INFERNO_TOKENS,
            CelebrationKind::PhoenixRebirth => &REBORN_TOKENS,
            CelebrationKind::IgnitionRelay => &RELAY_TOKENS,
            CelebrationKind::RunwayIgnition => &RUNWAY_TOKENS,
            CelebrationKind::ForgeGlint => &HOARD_TOKENS,
            CelebrationKind::StreakUpgrade => &STREAK_TOKENS,
            CelebrationKind::ThermalConvection => &DRAFT_TOKENS,
            CelebrationKind::CooldownSteam => &FORGE_TOKENS,
        };
        draw_token_slice(renderer, slice, bounds, w, h, t, p, exit_fade, pal, clip);
    }
}

fn reborn_token_colors(pal: CelebrationPalette, age: f32) -> (Color, Color, Color) {
    if age < 0.0 {
        (pal.cinder_bg, pal.ash, pal.cinder_ink)
    } else if age < 0.22 {
        let f = (age / 0.22).clamp(0.0, 1.0);
        if f < 0.42 {
            // Pure incandescent flash phase: light flash surface + dark cinder ink (>= 11:1 contrast)
            (
                pal.flash_bg,
                lerp_color(pal.flash_border, pal.gold_border, f / 0.42),
                pal.cinder_bg,
            )
        } else {
            // Same-polarity golden settle phase: zero mid-gray crossover on dark or light themes
            let g = (f - 0.42) / 0.58;
            (
                lerp_color(pal.pill_bg, pal.gold_bg, g),
                lerp_color(pal.flash_border, pal.gold_border, g),
                pal.gold_ink,
            )
        }
    } else {
        (pal.gold_bg, pal.gold_border, pal.gold_ink)
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_token_slice(
    renderer: &mut iced::Renderer,
    tokens: &[SceneToken],
    bounds: Rectangle,
    w: f32,
    h: f32,
    t: f32,
    p: f32,
    exit_fade: f32,
    pal: CelebrationPalette,
    clip: Rectangle,
) {
    for depth in 0..=2u8 {
        for (idx, tok) in tokens.iter().enumerate() {
            if tok.depth != depth {
                continue;
            }
            let depth_scale: f32 = match depth {
                0 => 0.84,
                1 => 0.98,
                _ => 1.10,
            };
            let depth_alpha = match depth {
                0 => 0.84,
                1 => 0.95,
                _ => 1.00,
            };
            let base_x = bounds.x + tok.nx * w;
            let base_y = bounds.y + tok.ny * h;
            let font_size = (11.5 * depth_scale).clamp(9.5, 14.0);

            match tok.behavior {
                TokenBehavior::Burninate { t_hit } => {
                    let delay = idx as f32 * 0.012;
                    if t < delay {
                        continue;
                    }
                    let age = t - t_hit;
                    if age > 1.35 {
                        continue;
                    }
                    let enter = ease_out_back(((t - delay) / 0.22).min(1.0));
                    let bob_y = (t * (1.8 + depth as f32 * 0.5) + tok.phase).sin() * 4.0;
                    let mut px = base_x;
                    let mut py = base_y + bob_y;
                    let mut scale = depth_scale * (0.82 + 0.18 * enter);
                    let pill_w = (tok.label.len() as f32 * font_size * 0.66 + 20.0).max(44.0);
                    let pill_h = 24.0 * depth_scale;

                    if age < 0.0 {
                        let panic = smoothstep(-0.42, -0.02, age);
                        if panic > 0.01 {
                            px += (t * 64.0 + tok.phase * 5.0).sin() * 3.6 * panic;
                            py += (t * 55.0 + tok.phase * 3.0).cos() * 2.5 * panic - 3.5 * panic;
                        }
                        let a = depth_alpha * exit_fade * smoothstep(delay, delay + 0.12, t);
                        let border_col = lerp_color(pal.token_border, pal.crack_mid, panic * 0.78);
                        draw_token_pill(
                            renderer,
                            Point::new(px, py),
                            Size::new(pill_w * scale, pill_h * scale),
                            with_alpha(pal.token_bg, a),
                            with_alpha(border_col, a),
                            with_alpha(pal.token_ink, a),
                            tok.label,
                            font_size * (0.88 + 0.12 * enter),
                            depth == 2,
                            clip,
                        );
                        if let Some(tag) = tok.callout
                            && panic > 0.14
                        {
                            let ta = a * smoothstep(0.14, 0.30, panic);
                            draw_callout(
                                renderer,
                                Point::new(px, py - pill_h * scale * 0.5 - 14.0),
                                tag,
                                ta,
                                pal,
                                clip,
                            );
                        }
                    } else if age < 0.72 {
                        let impulse = age.min(0.72);
                        let dir_y = if idx.is_multiple_of(2) { -1.0 } else { 1.0 };
                        px -= impulse * (48.0 + (idx % 5) as f32 * 6.0);
                        py += impulse * dir_y * (12.0 + (idx % 3) as f32 * 5.0);
                        let (bg, border, ink) = if age < 0.18 {
                            let f = age / 0.18;
                            scale *= 1.15 - 0.13 * f;
                            (
                                lerp_color(pal.flash_bg, pal.cinder_bg, f * f),
                                lerp_color(pal.flash_border, pal.crack_hot, f),
                                lerp_color(pal.cinder_bg, pal.crack_hot, f),
                            )
                        } else {
                            let c = (age - 0.18) / 0.54;
                            scale *= 1.02 - 0.12 * c;
                            (
                                pal.cinder_bg,
                                lerp_color(pal.crack_hot, pal.ash, c * 0.80),
                                lerp_color(pal.crack_hot, pal.ash, 0.36 + c * 0.52),
                            )
                        };
                        let a = depth_alpha * exit_fade;
                        let pw = pill_w * scale;
                        let ph = pill_h * scale;
                        draw_token_pill(
                            renderer,
                            Point::new(px, py),
                            Size::new(pw, ph),
                            with_alpha(bg, a),
                            with_alpha(border, a),
                            with_alpha(ink, a),
                            tok.label,
                            font_size,
                            false,
                            clip,
                        );
                        if let Some(tag) = tok.callout
                            && age < 0.40
                        {
                            let ta = (1.0 - smoothstep(0.18, 0.40, age)) * a;
                            draw_callout(
                                renderer,
                                Point::new(px, py - ph * 0.5 - 14.0),
                                tag,
                                ta,
                                pal,
                                clip,
                            );
                        }
                        if age >= 0.12 {
                            draw_ember_cracks(
                                renderer,
                                Point::new(px, py),
                                pw,
                                ph,
                                (1.0 - smoothstep(0.22, 0.70, age)) * a,
                                pal,
                            );
                        }
                    } else {
                        let d = age - 0.72;
                        let dir_y = if idx.is_multiple_of(2) { -1.0 } else { 1.0 };
                        let ox = base_x - 0.72 * (48.0 + (idx % 5) as f32 * 6.0);
                        let oy = base_y + bob_y + 0.72 * dir_y * (12.0 + (idx % 3) as f32 * 5.0);
                        let flake_a = (1.0 - smoothstep(0.14, 0.62, d)) * exit_fade;
                        if flake_a > 0.02 {
                            draw_ash_and_sparks(
                                renderer,
                                Point::new(ox, oy),
                                d,
                                t,
                                tok.phase,
                                flake_a,
                                pal,
                            );
                        }
                    }
                }
                TokenBehavior::SurgeUp { delay, speed } => {
                    if t < delay {
                        continue;
                    }
                    let lt = t - delay;
                    let enter = ease_out_back((lt / 0.24).min(1.0));
                    let a = depth_alpha * exit_fade * smoothstep(0.0, 0.16, lt);
                    let px = base_x + (t * 3.1 + tok.phase).sin() * 8.0;
                    let py =
                        base_y - (lt * speed).min(h * 0.24) + (t * 4.5 + tok.phase).cos() * 3.0;
                    let pill_w = (tok.label.len() as f32 * font_size * 0.66 + 22.0).max(46.0);
                    let pill_h = 25.0 * depth_scale;
                    let glow = 0.55 + 0.45 * (t * 7.5 + tok.phase).sin();
                    let border = lerp_color(pal.crack_mid, pal.gold_border, glow);
                    draw_token_pill(
                        renderer,
                        Point::new(px, py),
                        Size::new(
                            pill_w * (0.85 + 0.15 * enter),
                            pill_h * (0.85 + 0.15 * enter),
                        ),
                        with_alpha(pal.gold_bg, a),
                        with_alpha(border, a),
                        with_alpha(pal.gold_ink, a),
                        tok.label,
                        font_size,
                        depth == 2,
                        clip,
                    );
                    if let Some(tag) = tok.callout {
                        let ta = a * smoothstep(0.10, 0.24, p);
                        draw_callout(
                            renderer,
                            Point::new(px, py - pill_h * 0.5 - 15.0),
                            tag,
                            ta,
                            pal,
                            clip,
                        );
                    }
                }
                TokenBehavior::Reborn { old_label, t_forge } => {
                    let enter = ease_out_back(clamp01(p / 0.18));
                    let lift = ease_out_cubic(clamp01(p / 0.72));
                    let px = base_x + (t * 2.6 + tok.phase).sin() * 6.0;
                    let py = base_y + 38.0 * (1.0 - lift) - 24.0 * lift;
                    let age = t - t_forge;
                    let a = depth_alpha * exit_fade * smoothstep(0.02, 0.14, p);

                    let (bg, border, ink) = reborn_token_colors(pal, age);
                    let (label, scale_mul) = if age < 0.0 {
                        // Charred dark-ash exhausted token lifting off coals (>= 4.5:1 WCAG AA contrast)
                        (old_label, 0.94)
                    } else if age < 0.22 {
                        let f = (age / 0.22).clamp(0.0, 1.0);
                        (tok.label, 1.14 - 0.10 * f)
                    } else {
                        (tok.label, 1.04)
                    };

                    let pill_w = (label.len() as f32 * font_size * 0.66 + 22.0).max(50.0);
                    let pill_h = 25.0 * depth_scale;
                    let sw = pill_w * scale_mul * (0.85 + 0.15 * enter);
                    let sh = pill_h * scale_mul * (0.85 + 0.15 * enter);
                    draw_token_pill(
                        renderer,
                        Point::new(px, py),
                        Size::new(sw, sh),
                        with_alpha(bg, a),
                        with_alpha(border, a),
                        with_alpha(ink, a),
                        label,
                        font_size,
                        age >= 0.0,
                        clip,
                    );
                    if let Some(tag) = tok.callout
                        && age >= -0.05
                    {
                        let ta = a * smoothstep(-0.05, 0.18, age);
                        draw_callout(
                            renderer,
                            Point::new(px, py - sh * 0.5 - 15.0),
                            tag,
                            ta,
                            pal,
                            clip,
                        );
                    }
                }
                TokenBehavior::RelayScroll { phase } => {
                    let glide = smoothstep(0.04, 0.88, p);
                    let px = base_x + glide * w * 0.12;
                    let py = base_y + (t * 4.5 + phase).sin() * 5.0
                        - 10.0 * (glide * std::f32::consts::PI).sin();
                    let a = depth_alpha * exit_fade * smoothstep(0.04, 0.16, p);
                    let pill_w = (tok.label.len() as f32 * font_size * 0.66 + 20.0).max(46.0);
                    let pill_h = 23.0 * depth_scale;
                    draw_token_pill(
                        renderer,
                        Point::new(px, py),
                        Size::new(pill_w, pill_h),
                        with_alpha(pal.gold_bg, a),
                        with_alpha(pal.gold_border, a),
                        with_alpha(pal.gold_ink, a),
                        tok.label,
                        font_size,
                        depth == 2,
                        clip,
                    );
                    if let Some(tag) = tok.callout {
                        draw_callout(
                            renderer,
                            Point::new(px, py - pill_h * 0.5 - 14.0),
                            tag,
                            a,
                            pal,
                            clip,
                        );
                    }
                }
                TokenBehavior::Banner { t_lit } => {
                    let lit = smoothstep(t_lit, t_lit + 0.14, p);
                    let a = depth_alpha * exit_fade * smoothstep(0.03, 0.14, p);
                    let compact_font = (font_size * 0.88).clamp(9.0, 11.5);
                    let pill_w = (tok.label.len() as f32 * compact_font * 0.68 + 16.0).max(46.0);
                    let pill_h = 21.0;
                    let bg = lerp_color(pal.token_bg, pal.gold_bg, lit);
                    let border = lerp_color(pal.token_border, pal.gold_border, lit);
                    let ink = lerp_color(pal.token_ink, pal.gold_ink, lit);
                    let py = base_y - 3.0 * lit;
                    draw_token_pill(
                        renderer,
                        Point::new(base_x, py),
                        Size::new(pill_w, pill_h),
                        with_alpha(bg, a),
                        with_alpha(border, a),
                        with_alpha(ink, a),
                        tok.label,
                        compact_font,
                        lit > 0.5,
                        clip,
                    );
                    if let Some(tag) = tok.callout
                        && lit > 0.25
                    {
                        draw_callout(
                            renderer,
                            Point::new(base_x, py - pill_h * 0.5 - 14.0),
                            tag,
                            a * lit,
                            pal,
                            clip,
                        );
                    }
                }
                TokenBehavior::HoardCoin { phase } => {
                    let bounce = ((t * 5.2 + phase).sin().abs()) * 9.0;
                    let px = base_x + (t * 2.4 + phase).cos() * 4.0;
                    let py = base_y - bounce;
                    let a = depth_alpha * exit_fade * smoothstep(0.05, 0.18, p);
                    let pill_w = (tok.label.len() as f32 * font_size * 0.66 + 20.0).max(46.0);
                    let pill_h = 24.0 * depth_scale;
                    let glint = 0.5 + 0.5 * (t * 9.0 + phase).sin();
                    let border = lerp_color(pal.gold_border, pal.flash_bg, glint * 0.45);
                    draw_token_pill(
                        renderer,
                        Point::new(px, py),
                        Size::new(pill_w, pill_h),
                        with_alpha(pal.gold_bg, a),
                        with_alpha(border, a),
                        with_alpha(pal.gold_ink, a),
                        tok.label,
                        font_size,
                        true,
                        clip,
                    );
                    if let Some(tag) = tok.callout {
                        draw_callout(
                            renderer,
                            Point::new(px, py - pill_h * 0.5 - 15.0),
                            tag,
                            a,
                            pal,
                            clip,
                        );
                    }
                }
                TokenBehavior::Shatter429 { t_crack } => {
                    let age = t - t_crack;
                    let a = depth_alpha * exit_fade * smoothstep(0.04, 0.15, p);
                    let pill_w = 56.0;
                    let pill_h = 28.0;
                    let jitter = if (-0.20..0.25).contains(&age) {
                        (t * 72.0).sin() * 3.5
                    } else {
                        0.0
                    };
                    let px = base_x + jitter;
                    let py = base_y;
                    let crack_prog = smoothstep(0.0, 0.35, age);
                    let split = crack_prog * 14.0;
                    let body_a = a * (1.0 - smoothstep(0.32, 0.85, age));
                    if body_a > 0.02 {
                        let bg = if (0.0..0.16).contains(&age) {
                            lerp_color(pal.flash_bg, pal.cinder_bg, age / 0.16)
                        } else {
                            pal.cinder_bg
                        };
                        let border = lerp_color(pal.ash, pal.crack_mid, crack_prog);
                        draw_token_pill(
                            renderer,
                            Point::new(px - split * 0.35, py - split * 0.25),
                            Size::new(pill_w, pill_h),
                            with_alpha(bg, body_a),
                            with_alpha(border, body_a),
                            with_alpha(pal.crack_hot, body_a),
                            tok.label,
                            13.0,
                            true,
                            clip,
                        );
                        if age >= 0.0 {
                            draw_ember_cracks(
                                renderer,
                                Point::new(px - split * 0.35, py - split * 0.25),
                                pill_w,
                                pill_h,
                                body_a,
                                pal,
                            );
                        }
                    }
                    if age >= 0.05 {
                        draw_ash_and_sparks(
                            renderer,
                            Point::new(base_x, base_y),
                            (age - 0.05).min(0.65),
                            t,
                            tok.phase,
                            a * (1.0 - smoothstep(0.50, 1.10, age)),
                            pal,
                        );
                    }
                    if let Some(tag) = tok.callout
                        && age >= 0.0
                    {
                        draw_callout(
                            renderer,
                            Point::new(base_x, base_y - pill_h * 0.5 - 18.0),
                            tag,
                            a * smoothstep(0.0, 0.16, age),
                            pal,
                            clip,
                        );
                    }
                }
            }
        }
    }
}

fn draw_callout(
    renderer: &mut iced::Renderer,
    center: Point,
    tag: &str,
    alpha: f32,
    pal: CelebrationPalette,
    clip: Rectangle,
) {
    if alpha <= 0.02 {
        return;
    }
    let tag_w = tag.len() as f32 * 7.2 + 16.0;
    let tag_h = 19.0;
    let rect = Rectangle::new(
        Point::new(center.x - tag_w * 0.5, center.y - tag_h * 0.5),
        Size::new(tag_w, tag_h),
    );
    renderer.fill_quad(
        renderer::Quad {
            bounds: rect,
            border: Border {
                color: with_alpha(pal.crack_mid, alpha),
                width: 1.3,
                radius: 5.0.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba8(0, 0, 0, 0.30 * alpha),
                offset: Vector::new(0.0, 2.0),
                blur_radius: 6.0,
            },
            snap: true,
        },
        with_alpha(pal.callout_bg, alpha),
    );
    adv_text::Renderer::fill_text(
        renderer,
        RawText {
            content: tag.to_string(),
            bounds: rect.size(),
            size: 10.0.into(),
            line_height: adv_text::LineHeight::default(),
            font: Font {
                weight: Weight::Bold,
                ..Font::MONOSPACE
            },
            align_x: adv_text::Alignment::Center,
            align_y: alignment::Vertical::Center,
            shaping: adv_text::Shaping::Basic,
            wrapping: adv_text::Wrapping::None,
        },
        Point::new(rect.center_x(), rect.center_y()),
        with_alpha(pal.callout_ink, alpha),
        clip,
    );
}

fn draw_ember_cracks(
    renderer: &mut iced::Renderer,
    center: Point,
    pw: f32,
    ph: f32,
    glow: f32,
    pal: CelebrationPalette,
) {
    if glow <= 0.04 {
        return;
    }
    for k in 0..3usize {
        let kf = k as f32;
        let cx = center.x - pw * 0.28 + kf * (pw * 0.26);
        let cy = center.y + ((k % 2) as f32 - 0.5) * ph * 0.24;
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle::new(Point::new(cx, cy - 1.1), Size::new(pw * 0.20, 2.2)),
                border: Border {
                    radius: 1.0.into(),
                    ..Default::default()
                },
                shadow: Shadow::default(),
                snap: false,
            },
            with_alpha(pal.crack_hot, glow * 0.92),
        );
    }
}

fn draw_ash_and_sparks(
    renderer: &mut iced::Renderer,
    origin: Point,
    d: f32,
    t: f32,
    phase: f32,
    alpha: f32,
    pal: CelebrationPalette,
) {
    for k in 0..5usize {
        let kf = k as f32;
        let seed = phase + kf * 2.17;
        let vx = -22.0 - (seed.sin().abs() * 44.0);
        let vy = -24.0 - (seed.cos().abs() * 34.0);
        let fx = origin.x + (kf - 2.0) * 6.0 + vx * d + (t * 5.2 + seed).sin() * 4.5;
        let fy = origin.y + ((k % 3) as f32 - 1.0) * 5.0 + vy * d;
        let sz = 3.8 + (k % 3) as f32 * 1.4;
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle::new(
                    Point::new(fx - sz * 0.5, fy - sz * 0.35),
                    Size::new(sz, sz * 0.68),
                ),
                border: Border {
                    radius: 1.0.into(),
                    ..Default::default()
                },
                shadow: Shadow::default(),
                snap: false,
            },
            with_alpha(pal.ash, alpha * 0.90),
        );
    }
    for k in 0..4usize {
        let kf = k as f32;
        let seed = phase * 1.7 + kf * 3.11;
        let angle = seed * 2.1;
        let sx = origin.x + angle.cos() * d * (38.0 + kf * 14.0);
        let sy = origin.y - d * (34.0 + kf * 15.0) + angle.sin() * d * 16.0;
        let twinkle = 0.55 + 0.45 * (t * 18.0 + seed).sin();
        let r = 3.0 + (k % 2) as f32 * 1.2;
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle::new(Point::new(sx - r * 0.5, sy - r * 0.5), Size::new(r, r)),
                border: Border {
                    radius: (r * 0.5).into(),
                    ..Default::default()
                },
                shadow: Shadow::default(),
                snap: false,
            },
            with_alpha(pal.spark, alpha * twinkle),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_token_pill(
    renderer: &mut iced::Renderer,
    center: Point,
    size: Size,
    bg: Color,
    border: Color,
    txt_col: Color,
    label: &str,
    font_size: f32,
    elevated: bool,
    clip: Rectangle,
) {
    let rect = Rectangle::new(
        Point::new(center.x - size.width * 0.5, center.y - size.height * 0.5),
        size,
    );
    renderer.fill_quad(
        renderer::Quad {
            bounds: rect,
            border: Border {
                color: border,
                width: 1.3,
                radius: 7.0.into(),
            },
            shadow: if elevated {
                Shadow {
                    color: Color::from_rgba8(0, 0, 0, 0.28 * bg.a),
                    offset: Vector::new(0.0, 3.0),
                    blur_radius: 8.0,
                }
            } else {
                Shadow::default()
            },
            snap: false,
        },
        bg,
    );
    adv_text::Renderer::fill_text(
        renderer,
        RawText {
            content: label.to_string(),
            bounds: size,
            size: font_size.into(),
            line_height: adv_text::LineHeight::default(),
            font: Font {
                weight: Weight::Bold,
                ..Font::MONOSPACE
            },
            align_x: adv_text::Alignment::Center,
            align_y: alignment::Vertical::Center,
            shaping: adv_text::Shaping::Basic,
            wrapping: adv_text::Wrapping::None,
        },
        Point::new(rect.center_x(), rect.center_y()),
        txt_col,
        clip,
    );
}

// ============================================================================
// Overlay View (Tier 1 Dismissible Spectacles + Tier 2/3 Non-Blocking Flourishes)
// ============================================================================

/// Renders the active milestone celebration overlay, or `None` when quiescent.
///
/// - Tier 1 spectacles (`is_spectacle() && mode != SubtleToast`) cover the viewport with a
///   dismissible dragon-fire backdrop, GPU Hero Trogdor + Navier-Stokes flames + medieval
///   token scene, editorial HUD card, and **Dismiss (Esc)** / **Turn off** controls.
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
                    iced::widget::image(icon::hero_splash())
                        .width(78)
                        .height(100),
                    column![
                        row![
                            container(Space::new().width(8).height(8)).style(move |_| {
                                container::Style {
                                    background: Some(accent.into()),
                                    border: Border {
                                        radius: 4.into(),
                                        ..Default::default()
                                    },
                                    ..Default::default()
                                }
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
                    .spacing(6)
                    .width(Fill),
                ]
                .spacing(16)
                .align_y(Alignment::Center),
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
            .spacing(12),
        )
        .padding(20)
        .max_width(580)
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

    // Animated or CaptureFrozen Tier 1 spectacle: full-viewport GPU shader + Medieval AI Token widget + HUD.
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
        stack![
            shader(CelebrationShader {
                kind: active.kind,
                theme,
                time: elapsed,
                duration: duration_secs,
                generation: active.generation,
                frozen: matches!(active.mode, CelebrationMode::CaptureFrozen(_)),
            })
            .width(Fill)
            .height(Fill),
            Element::new(MedievalTokenSceneWidget {
                kind: active.kind,
                time: elapsed,
                duration: duration_secs,
                theme,
            }),
        ]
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
        column![header, text(detail).size(12).color(pal.card_muted)]
            .spacing(4)
            .width(Fill),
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
            generation: active.generation,
            frozen: matches!(active.mode, CelebrationMode::CaptureFrozen(_)),
        })
        .width(Fill)
        .height(Fill);

        let token_layer: Element<'a, M> = Element::new(MedievalTokenSceneWidget {
            kind: active.kind,
            time: elapsed,
            duration: duration_secs,
            theme,
        });

        container(
            stack![fx_layer, token_layer, pill_layer]
                .width(Fill)
                .height(Fill),
        )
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
// WGSL Fragment Shader — 10 Medieval Trogdor Dragon-Fire Scenes + FluidSim + Hero Sprite
// ============================================================================

const CELEBRATION_WGSL: &str = r#"
struct CelebrationUniform {
    kind: u32,
    theme_mode: u32,
    is_srgb: u32,
    is_static: u32,
    time: f32,
    duration: f32,
    width: f32,
    height: f32,
    hero_cx: f32,
    hero_cy: f32,
    hero_w: f32,
    hero_h: f32,
    hero_rot: f32,
    hero_sx: f32,
    hero_sy: f32,
    hero_alpha: f32,
    hero_flip: f32,
    snout_x: f32,
    snout_y: f32,
    jet_power: f32,
    aim_dir_x: f32,
    aim_dir_y: f32,
    shockwave: f32,
    flex_accent: f32,
    ember_alpha: f32,
    veil_alpha: f32,
    fire_boost: f32,
    global_fade: f32,
    veil_rgb: vec4f,
    silhouette_rgb: vec4f,
}

@group(0) @binding(0) var<uniform> u: CelebrationUniform;
@group(0) @binding(1) var hero_tex: texture_2d<f32>;
@group(0) @binding(2) var hero_sampler: sampler;
@group(0) @binding(3) var fluid_tex: texture_2d<f32>;
@group(0) @binding(4) var fluid_sampler: sampler;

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

fn safe_pow(x: f32, e: f32) -> f32 {
    return select(0.0, pow(max(x, 1e-6), e), x > 0.0);
}

fn safe_pow3(v: vec3f, e: f32) -> vec3f {
    return vec3f(safe_pow(v.x, e), safe_pow(v.y, e), safe_pow(v.z, e));
}

fn hash21(p: vec2f) -> f32 {
    let h = dot(p, vec2f(127.1, 311.7));
    return fract(sin(h) * 43758.5453);
}

fn noise2d(p: vec2f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u0 = f * f * (3.0 - 2.0 * f);
    let a = hash21(i);
    let b = hash21(i + vec2f(1.0, 0.0));
    let c = hash21(i + vec2f(0.0, 1.0));
    let d = hash21(i + vec2f(1.0, 1.0));
    return mix(mix(a, b, u0.x), mix(c, d, u0.x), u0.y);
}

fn fbm3(p: vec2f) -> f32 {
    var v = 0.0;
    var amp = 0.55;
    var q = p;
    for (var i = 0; i < 3; i = i + 1) {
        v = v + amp * noise2d(q);
        q = q * 2.08 + vec2f(11.3, 7.1);
        amp = amp * 0.5;
    }
    return v;
}

// True physical Planckian Blackbody T^4 dragon fire (incandescent white-gold -> blazing orange -> deep crimson).
// ZERO plasma, ZERO cyan, ZERO magenta, ZERO green!
fn planck_blackbody_hdr(temp_norm: f32) -> vec3f {
    let t_k = clamp(temp_norm * 2050.0, 1.0, 3600.0);
    let cx = (0.860117757 + 1.54118254e-4 * t_k + 1.28641212e-7 * t_k * t_k)
        / (1.0 + 8.42420235e-4 * t_k + 7.08145163e-7 * t_k * t_k);
    let cy = (0.317398726 + 4.22806245e-5 * t_k + 4.20481691e-8 * t_k * t_k)
        / (1.0 - 2.89741816e-5 * t_k + 1.61456053e-7 * t_k * t_k);

    let d = max(2.0 * cx - 8.0 * cy + 4.0, 1e-4);
    let xyz = vec3f(3.0 * cx / d, 2.0 * cy / d, 1.0 - (3.0 * cx + 2.0 * cy) / d);
    let xy_norm = vec3f(xyz.x / max(xyz.y, 1e-4), 1.0, xyz.z / max(xyz.y, 1e-4));

    let rgb = mat3x3<f32>(
        vec3f( 3.2406, -0.9689,  0.0557),
        vec3f(-1.5372,  1.8758, -0.2040),
        vec3f(-0.4986,  0.0415,  1.0570),
    ) * xy_norm;

    let lum = safe_pow(t_k * 0.000375, 4.0);
    return max(rgb, vec3f(0.0)) * lum;
}

// Theme-matched fire ramp for medieval fire-lit props (braziers, roofs, lava, coals, halo, forged crown).
// Matches burnination.wgsl & flame.wgsl across all 5 desktop themes (0=Graphite, 1=Midnight, 2=Paper, 3=DreSynth, 4=Pedurple).
fn ember_fire_rgb(t_in: f32) -> vec3f {
    let t = clamp(t_in, 0.0, 1.35);
    if (u.theme_mode == 1u) {
        // Midnight — indigo -> cobalt -> blazing sapphire -> sky cyan -> ice-white core.
        let c0 = vec3f(0.02, 0.06, 0.34);
        let c1 = vec3f(0.04, 0.22, 0.86);
        let c2 = vec3f(0.08, 0.58, 1.00);
        let c3 = vec3f(0.42, 0.86, 1.00);
        let c4 = vec3f(0.86, 0.97, 1.00);
        var col = mix(c0, c1, smoothstep(0.05, 0.35, t));
        col = mix(col, c2, smoothstep(0.32, 0.68, t));
        col = mix(col, c3, smoothstep(0.64, 1.02, t));
        col = mix(col, c4, smoothstep(0.98, 1.32, t));
        return encode_output(col);
    }
    if (u.theme_mode == 3u) {
        // Dre-Synth — deep violet -> hot magenta -> electric cyan -> neon mint -> white-cyan core.
        let c0 = vec3f(0.24, 0.01, 0.34);
        let c1 = vec3f(0.88, 0.06, 0.74);
        let c2 = vec3f(0.14, 0.76, 1.00);
        let c3 = vec3f(0.10, 0.98, 0.78);
        let c4 = vec3f(0.84, 1.00, 0.96);
        var col = mix(c0, c1, smoothstep(0.05, 0.35, t));
        col = mix(col, c2, smoothstep(0.32, 0.68, t));
        col = mix(col, c3, smoothstep(0.64, 1.02, t));
        col = mix(col, c4, smoothstep(0.98, 1.32, t));
        return encode_output(col);
    }
    if (u.theme_mode == 4u) {
        // Pedurple — indigo-plum -> royal Twitch purple -> bright violet -> orchid -> lavender-white core.
        let c0 = vec3f(0.14, 0.02, 0.36);
        let c1 = vec3f(0.48, 0.12, 0.94);
        let c2 = vec3f(0.68, 0.34, 1.00);
        let c3 = vec3f(0.86, 0.62, 1.00);
        let c4 = vec3f(0.96, 0.88, 1.00);
        var col = mix(c0, c1, smoothstep(0.05, 0.35, t));
        col = mix(col, c2, smoothstep(0.32, 0.68, t));
        col = mix(col, c3, smoothstep(0.64, 1.02, t));
        col = mix(col, c4, smoothstep(0.98, 1.32, t));
        return encode_output(col);
    }
    // Graphite (0) & Paper (2) — deep crimson -> blazing orange -> radiant gold -> cream.
    let c0 = vec3f(0.32, 0.02, 0.005);
    let c1 = vec3f(0.92, 0.12, 0.01);
    let c2 = vec3f(1.00, 0.44, 0.03);
    let c3 = vec3f(1.00, 0.80, 0.16);
    let c4 = vec3f(1.00, 0.96, 0.72);
    var col = mix(c0, c1, smoothstep(0.05, 0.35, t));
    col = mix(col, c2, smoothstep(0.32, 0.68, t));
    col = mix(col, c3, smoothstep(0.64, 1.02, t));
    col = mix(col, c4, smoothstep(0.98, 1.32, t));
    return encode_output(col);
}

// Theme-matched firelight bounce tint for stone masonry & forged iron rim highlights (linear RGB).
fn theme_fire_tint() -> vec3f {
    if (u.theme_mode == 1u) {
        return vec3f(0.16, 0.64, 1.00);
    }
    if (u.theme_mode == 3u) {
        return vec3f(0.24, 0.92, 0.86);
    }
    if (u.theme_mode == 4u) {
        return vec3f(0.68, 0.34, 1.00);
    }
    return vec3f(1.00, 0.52, 0.10);
}

// 5-theme dragon fire blackbody HDR matching burnination.wgsl & flame.wgsl exactly.
fn dragon_fire_hdr(temp_norm: f32) -> vec3f {
    let t = clamp(temp_norm * u.fire_boost, 0.0, 1.45);
    if (u.theme_mode == 1u) {
        // Midnight — blue-shifted dragon fire (indigo -> cobalt -> sapphire -> cyan -> ice-white core).
        let lum = safe_pow(t * 0.86, 3.6);
        let c0 = vec3f(0.03, 0.09, 0.65);
        let c1 = vec3f(0.05, 0.28, 1.38);
        let c2 = vec3f(0.10, 0.68, 2.05);
        let c3 = vec3f(0.42, 1.28, 2.55);
        let c4 = vec3f(1.85, 2.55, 3.10);
        var col = mix(c0, c1, smoothstep(0.20, 0.48, t));
        col = mix(col, c2, smoothstep(0.46, 0.78, t));
        col = mix(col, c3, smoothstep(0.76, 1.08, t));
        col = mix(col, c4, smoothstep(1.06, 1.40, t));
        return col * max(lum, 0.05);
    }
    if (u.theme_mode == 2u) {
        // Paper — sculptural studio blackbody (dark cherry curls -> crimson -> fiery orange -> gold -> cream).
        let lum = safe_pow(t * 0.96, 3.1);
        let c0 = vec3f(0.16, 0.008, 0.010);
        let c1 = vec3f(0.68, 0.032, 0.008);
        let c2 = vec3f(1.55, 0.240, 0.012);
        let c3 = vec3f(2.65, 0.920, 0.085);
        let c4 = vec3f(3.60, 2.550, 1.150);
        var col = mix(c0, c1, smoothstep(0.18, 0.44, t));
        col = mix(col, c2, smoothstep(0.42, 0.72, t));
        col = mix(col, c3, smoothstep(0.70, 1.02, t));
        col = mix(col, c4, smoothstep(1.00, 1.38, t));
        return col * max(lum, 0.14);
    }
    if (u.theme_mode == 3u) {
        // Dre-Synth — synthwave dragon fire (deep violet -> hot magenta -> electric cyan -> neon mint -> white-cyan core).
        let lum = safe_pow(t * 0.88, 3.4);
        let c0 = vec3f(0.42, 0.02, 0.55);
        let c1 = vec3f(1.48, 0.06, 1.18);
        let c2 = vec3f(0.22, 1.15, 1.85);
        let c3 = vec3f(0.06, 2.35, 1.72);
        let c4 = vec3f(1.75, 3.15, 2.80);
        var col = mix(c0, c1, smoothstep(0.18, 0.46, t));
        col = mix(col, c2, smoothstep(0.44, 0.76, t));
        col = mix(col, c3, smoothstep(0.74, 1.08, t));
        col = mix(col, c4, smoothstep(1.06, 1.40, t));
        return col * max(lum, 0.05);
    }
    if (u.theme_mode == 4u) {
        // Pedurple — royal ultraviolet dragon fire (indigo-plum -> #9146FF -> bright violet -> orchid -> lavender-white core).
        let lum = safe_pow(t * 0.88, 3.4);
        let c0 = vec3f(0.18, 0.02, 0.62);
        let c1 = vec3f(0.62, 0.12, 1.65);
        let c2 = vec3f(1.08, 0.42, 2.30);
        let c3 = vec3f(1.78, 1.02, 2.75);
        let c4 = vec3f(2.65, 2.15, 3.25);
        var col = mix(c0, c1, smoothstep(0.18, 0.46, t));
        col = mix(col, c2, smoothstep(0.44, 0.76, t));
        col = mix(col, c3, smoothstep(0.74, 1.08, t));
        col = mix(col, c4, smoothstep(1.06, 1.40, t));
        return col * max(lum, 0.05);
    }
    // Graphite — pure physical Planckian blackbody dragon fire!
    return planck_blackbody_hdr(t);
}

fn aces_filmic(x: vec3f) -> vec3f {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / max(x * (c * x + d) + e, vec3f(1e-5)), vec3f(0.0), vec3f(1.0));
}

fn encode_output(linear_rgb: vec3f) -> vec3f {
    let c = clamp(linear_rgb, vec3f(0.0), vec3f(1.0));
    if (u.is_srgb != 0u) {
        return c;
    }
    return safe_pow3(c, 1.0 / 2.2);
}

fn srgb_to_linear(srgb: vec3f) -> vec3f {
    return safe_pow3(clamp(srgb, vec3f(0.0), vec3f(1.0)), 2.2);
}

fn blend_over(dst: vec4f, src_rgb: vec3f, src_a: f32) -> vec4f {
    let sa = clamp(src_a, 0.0, 1.0);
    if (sa <= 0.001) {
        return dst;
    }
    let inv_a = 1.0 - sa;
    let combined_a = sa + dst.w * inv_a;
    if (combined_a <= 1e-4) {
        return vec4f(0.0);
    }
    let rgb = (src_rgb * sa + dst.xyz * dst.w * inv_a) / combined_a;
    return vec4f(rgb, combined_a);
}

fn sd_box(p: vec2f, b: vec2f) -> f32 {
    let d = abs(p) - b;
    return length(max(d, vec2f(0.0))) + min(max(d.x, d.y), 0.0);
}

fn sd_seg(p: vec2f, a: vec2f, b: vec2f) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
    return length(pa - ba * h);
}

// Isosceles triangle roof with base 2*bw at y=0 and apex at y=-bh (screen +y is down).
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

// Crisp animated procedural dragon-fire plume anchored at `base` rising upward (-y).
fn local_flame_temp(p_asp: vec2f, base_asp: vec2f, radius: f32, height: f32, seed: f32) -> f32 {
    let rel = p_asp - base_asp;
    let up = -rel.y;
    if (up < -radius * 0.6 || up > height * 1.45 || abs(rel.x) > radius * 2.4) {
        return 0.0;
    }
    let h_norm = clamp(up / max(height, 1e-4), 0.0, 1.35);
    let sway = (fbm3(vec2f(rel.x * 8.0 + seed, up * 9.0 - u.time * 5.2)) - 0.5) * radius * (0.45 + 1.15 * h_norm);
    let half_w = radius * (1.0 - 0.68 * h_norm) * (1.0 + 0.16 * sin(u.time * 9.0 + seed * 3.0 + up * 22.0));
    let dx = abs(rel.x + sway) / max(half_w, 0.004);
    let turb = fbm3(vec2f((rel.x + sway) * 14.0 + seed * 5.0, up * 16.0 - u.time * 7.8));
    let shape = (1.0 - dx * dx) * (1.0 - smoothstep(0.35, 1.22, h_norm + (0.5 - turb) * 0.42));
    let base_cap = smoothstep(-radius * 0.55, radius * 0.12, up);
    return clamp(shape * base_cap * (1.05 + 0.45 * turb), 0.0, 1.45);
}

fn rot2(p: vec2f, angle: f32) -> vec2f {
    let c = cos(angle);
    let s = sin(angle);
    return vec2f(p.x * c - p.y * s, p.x * s + p.y * c);
}

// 3D beveled 24k gold bullion ingot with top sheen, recessed mint stamp, side chamfer, and dark bronze rim.
fn draw_gold_bar(
    p_asp: vec2f,
    center: vec2f,
    hw: f32,
    hh: f32,
    angle: f32,
    seed: f32,
    dst_in: vec4f,
) -> vec4f {
    let q = rot2(p_asp - center, angle);
    if (abs(q.x) > hw + 0.012 || abs(q.y) > hh + 0.012) {
        return dst_in;
    }
    // Trapezoidal bullion silhouette: narrower top crown (0.76*hw), full width base (1.0*hw).
    let y_t = clamp((q.y + hh) / max(2.0 * hh, 1e-4), 0.0, 1.0);
    let half_w_at_y = mix(hw * 0.74, hw, y_t);
    let d_bar = max(abs(q.x) - half_w_at_y, abs(q.y) - hh);
    let aa = 0.0024;
    let alpha = (1.0 - smoothstep(-aa, aa, d_bar)) * u.global_fade;
    if (alpha <= 0.005) {
        return dst_in;
    }

    // Crisp dark antique-bronze outline so stacked ingots separate cleanly.
    let outline = 1.0 - smoothstep(-0.0046, -0.0014, d_bar);
    let rim_col = vec3f(0.18, 0.08, 0.01);

    // 3 metallic faces: luminous top bevel, burnished front face with stamp, deep bronze bottom/right chamfer.
    let top_face = 1.0 - smoothstep(-hh * 0.24, -hh * 0.06, q.y);
    let bot_shadow = smoothstep(hh * 0.56, hh * 0.92, q.y);
    let right_side = smoothstep(half_w_at_y * 0.58, half_w_at_y * 0.96, q.x);

    let sweep = 0.5 + 0.5 * sin(u.time * 4.2 + seed * 2.7 + (q.x * 18.0 - q.y * 12.0));
    let spec_band = smoothstep(0.68, 0.98, sweep);

    let gold_deep = vec3f(0.44, 0.21, 0.01);
    let gold_mid = vec3f(0.95, 0.62, 0.04);
    let gold_bright = vec3f(1.00, 0.84, 0.18);
    let gold_crown = vec3f(1.00, 0.94, 0.46);

    var col = mix(gold_mid, gold_bright, 0.35 + 0.45 * (1.0 - y_t));
    // Engraved inner bullion stamp rectangle on the front face
    let d_stamp = sd_box(q - vec2f(0.0, hh * 0.24), vec2f(hw * 0.54, hh * 0.26));
    let stamp_groove = (1.0 - smoothstep(0.0, 0.0022, abs(d_stamp))) * (1.0 - top_face);
    let stamp_inner = (1.0 - smoothstep(-0.002, 0.001, d_stamp)) * (1.0 - top_face);
    col = mix(col, gold_deep * 1.15, stamp_groove * 0.62);
    col = mix(col, gold_bright, stamp_inner * 0.18);

    // Apply bright top crown bevel, shaded right bevel, and bottom base shadow
    col = mix(col, gold_crown, top_face * 0.82);
    col = mix(col, gold_deep, right_side * 0.52 + bot_shadow * 0.55);
    // Crisp specular ridge separating top face from front face
    let ridge = exp(-abs(q.y + hh * 0.14) * 340.0) * (1.0 - right_side * 0.4);
    col = mix(col, vec3f(1.00, 0.98, 0.80), clamp(ridge * 0.85 + spec_band * (0.28 + 0.32 * top_face), 0.0, 0.92));
    col = mix(col, rim_col, outline * 0.90);

    return blend_over(dst_in, encode_output(col), alpha);
}

// Minted medieval gold coin with milled thickness rim, raised bezel, stamped inner ring, and moving metallic sheen.
fn draw_gold_coin(
    p_asp: vec2f,
    center: vec2f,
    rx: f32,
    ry: f32,
    angle: f32,
    seed: f32,
    dst_in: vec4f,
) -> vec4f {
    let q = rot2(p_asp - center, angle);
    let thick = ry * 0.36;
    if (abs(q.x) > rx + 0.008 || abs(q.y) > ry + thick + 0.008) {
        return dst_in;
    }
    var out = dst_in;
    let inv_r = vec2f(1.0 / max(rx, 1e-4), 1.0 / max(ry, 1e-4));
    let aa = 0.09;

    // 1. Milled coin edge thickness shifted downward
    let q_edge = q - vec2f(0.0, thick);
    let d_edge = length(q_edge * inv_r) - 1.0;
    let edge_a = (1.0 - smoothstep(-aa, aa, d_edge)) * u.global_fade;
    if (edge_a > 0.005) {
        let edge_rim = 1.0 - smoothstep(-0.22, -0.02, d_edge);
        let mill = 0.85 + 0.15 * sin(q.x * 420.0 + seed * 5.0);
        let edge_col = mix(vec3f(0.56, 0.31, 0.03) * mill, vec3f(0.18, 0.08, 0.01), edge_rim * 0.85);
        out = blend_over(out, encode_output(edge_col), edge_a);
    }

    // 2. Top stamped gold face
    let r_norm = length(q * inv_r);
    let d_face = r_norm - 1.0;
    let face_a = (1.0 - smoothstep(-aa, aa, d_face)) * u.global_fade;
    if (face_a > 0.005) {
        let outline = 1.0 - smoothstep(-0.18, -0.02, d_face);
        let outer_bevel = smoothstep(0.66, 0.88, r_norm) * (1.0 - outline);
        let inner_ring = exp(-abs(r_norm - 0.64) * 28.0);
        let sheen_dir = dot(normalize(q * inv_r + vec2f(1e-4, -1e-4)), vec2f(-0.62, -0.78));
        let glint = smoothstep(0.58, 0.96, 0.5 + 0.5 * sin(u.time * 5.2 + seed * 3.7 + q.x * 36.0));

        // Central stamped dragon V emblem
        let qn = q * inv_r;
        let d_v = min(
            sd_seg(qn, vec2f(-0.26, -0.22), vec2f(0.0, 0.28)),
            sd_seg(qn, vec2f(0.0, 0.28), vec2f(0.26, -0.22)),
        );
        let v_emboss = 1.0 - smoothstep(0.08, 0.16, d_v);

        let gold_dark = vec3f(0.50, 0.26, 0.01);
        let gold_mid = vec3f(0.96, 0.65, 0.04);
        let gold_hi = vec3f(1.00, 0.92, 0.42);

        var col = mix(gold_dark, gold_mid, clamp(0.55 + 0.45 * sheen_dir, 0.0, 1.0));
        col = mix(col, gold_hi, outer_bevel * (0.45 + 0.45 * max(sheen_dir, 0.0)));
        col = mix(col, gold_dark * 0.9, inner_ring * 0.55);
        col = mix(col, gold_hi, v_emboss * 0.52 + glint * 0.34);
        col = mix(col, vec3f(0.19, 0.09, 0.01), outline * 0.88);
        out = blend_over(out, encode_output(col), face_a);
    }
    return out;
}

// Brilliant-cut faceted diamond (flat table, angled crown facets, pointed V-pavilion, prismatic sparkle).
fn draw_diamond(
    p_asp: vec2f,
    center: vec2f,
    size: f32,
    angle: f32,
    seed: f32,
    dst_in: vec4f,
) -> vec4f {
    let q = rot2(p_asp - center, angle) / max(size, 1e-4);
    if (abs(q.x) > 1.35 || abs(q.y) > 1.35) {
        return dst_in;
    }
    // Crown + pavilion silhouette: top table y = -0.78, girdle y = -0.22 (|x| = 1.0), pavilion tip y = +1.0.
    let d_top = -0.78 - q.y;
    let d_crown_side = (abs(q.x) - 0.58) * 0.79 - (q.y + 0.78) * 0.61;
    let d_pavilion = abs(q.x) * 0.77 + (q.y - 1.0) * 0.63;
    let d_gem = max(d_top, max(d_crown_side, d_pavilion));
    let aa = 0.07;
    let alpha = (1.0 - smoothstep(-aa, aa, d_gem)) * u.global_fade;
    if (alpha <= 0.005) {
        return dst_in;
    }

    let outline = 1.0 - smoothstep(-0.14, -0.02, d_gem);
    let in_crown = 1.0 - smoothstep(-0.24, -0.18, q.y);

    // Distinct internal diamond facets
    let table_cut = (1.0 - smoothstep(0.40, 0.46, abs(q.x))) * in_crown;
    let pav_center_w = max(0.42 * (1.0 - clamp((q.y + 0.22) / 1.22, 0.0, 1.0)), 0.01);
    let pav_center = (1.0 - smoothstep(pav_center_w - 0.05, pav_center_w + 0.05, abs(q.x))) * (1.0 - in_crown);
    let is_left = 1.0 - smoothstep(-0.04, 0.04, q.x);

    let flash = smoothstep(0.50, 0.96, 0.5 + 0.5 * sin(u.time * 7.8 + seed * 4.3 + q.x * 3.0 - q.y * 2.5));
    let fire_prism = vec3f(1.00, 0.96, 0.88) * 0.55 + vec3f(0.70, 0.94, 1.00) * 0.45;

    let ice_dark = vec3f(0.32, 0.52, 0.72);
    let ice_mid = vec3f(0.68, 0.88, 0.99);
    let ice_bright = vec3f(0.95, 0.99, 1.00);

    // Pavilion facets (left brighter, center icy bright, right cooler steel-blue shadow)
    var col = mix(ice_dark, ice_mid, is_left * 0.82);
    col = mix(col, ice_bright, pav_center * 0.78);
    // Crown facets (bright beveled crown + brilliant top table)
    let crown_col = mix(ice_mid * 0.95, ice_bright, is_left * 0.65 + table_cut * 0.75);
    col = mix(col, crown_col, in_crown);

    // Crisp internal facet ridge lines (girdle line + V pavilion ribs)
    let girdle_line = exp(-abs(q.y + 0.22) * 32.0);
    let rib_line = exp(-abs(abs(q.x) - pav_center_w) * 28.0) * (1.0 - in_crown);
    col = mix(col, vec3f(1.00, 1.00, 1.00), clamp((girdle_line + rib_line) * 0.65 + flash * 0.45, 0.0, 0.95));
    col = mix(col, fire_prism, flash * in_crown * 0.55);
    col = mix(col, vec3f(0.14, 0.22, 0.34), outline * 0.88);

    return blend_over(dst_in, encode_output(col), alpha);
}

// Faceted emerald-cut octagon gemstone (Rubies, Emeralds, Sapphires, Amethysts) with stepped bevels & inner fire.
fn draw_gem(
    p_asp: vec2f,
    center: vec2f,
    rx: f32,
    ry: f32,
    angle: f32,
    col_dark: vec3f,
    col_mid: vec3f,
    col_hi: vec3f,
    seed: f32,
    dst_in: vec4f,
) -> vec4f {
    let q = rot2(p_asp - center, angle);
    if (abs(q.x) > rx * 1.25 || abs(q.y) > ry * 1.25) {
        return dst_in;
    }
    let qn = vec2f(q.x / max(rx, 1e-4), q.y / max(ry, 1e-4));
    let d_oct = max(
        abs(qn.x) - 0.88,
        max(abs(qn.y) - 0.96, (abs(qn.x) + abs(qn.y)) * 0.72 - 1.04),
    );
    let aa = 0.07;
    let alpha = (1.0 - smoothstep(-aa, aa, d_oct)) * u.global_fade;
    if (alpha <= 0.005) {
        return dst_in;
    }

    let outline = 1.0 - smoothstep(-0.14, -0.02, d_oct);
    // Stepped inner emerald-cut table facet
    let in_table = 1.0 - smoothstep(-0.38, -0.30, d_oct);
    let table_rim = exp(-abs(d_oct + 0.34) * 28.0);
    // Quadrant bevel lighting: upper-left catches bright firelight, lower-right deep jewel shadow
    let upper_left = clamp(0.5 - 0.45 * qn.x - 0.45 * qn.y, 0.0, 1.0);
    let glint = smoothstep(0.55, 0.96, 0.5 + 0.5 * sin(u.time * 6.4 + seed * 3.9 + qn.x * 2.2 - qn.y * 2.0));

    var col = mix(col_dark, col_mid, 0.25 + 0.75 * upper_left);
    // Stepped table interior: rich deep jewel core with bright specular top-left corner
    let table_col = mix(col_mid, col_hi, clamp(0.32 + 0.55 * upper_left, 0.0, 1.0));
    col = mix(col, table_col, in_table * 0.88);
    // Crisp specular edge highlights & animated jewel twinkle
    col = mix(col, mix(col_hi, vec3f(1.0, 0.99, 0.96), 0.72), clamp(table_rim * 0.62 + glint * 0.48, 0.0, 0.92));
    col = mix(col, col_dark * 0.28, outline * 0.90);

    return blend_over(dst_in, encode_output(col), alpha);
}

// Sharp 4-point + diagonal cross jewel sparkle glint.
fn draw_sparkle(
    p_asp: vec2f,
    pos: vec2f,
    scale: f32,
    tint: vec3f,
    phase: f32,
    dst_in: vec4f,
) -> vec4f {
    let dg = (p_asp - pos) / max(scale, 1e-4);
    if (abs(dg.x) > 0.08 || abs(dg.y) > 0.08) {
        return dst_in;
    }
    let star_axis = exp(-abs(dg.x) * 280.0 - abs(dg.y) * 62.0)
        + exp(-abs(dg.y) * 280.0 - abs(dg.x) * 62.0);
    let d_diag = rot2(dg, 0.785398);
    let star_diag = (exp(-abs(d_diag.x) * 320.0 - abs(d_diag.y) * 95.0)
        + exp(-abs(d_diag.y) * 320.0 - abs(d_diag.x) * 95.0)) * 0.55;
    let core = exp(-dot(dg, dg) * 14000.0) * 0.90;
    let twinkle = 0.45 + 0.55 * sin(u.time * 8.8 + phase);
    let a = clamp((star_axis + star_diag + core) * twinkle * u.global_fade, 0.0, 1.0);
    if (a <= 0.02) {
        return dst_in;
    }
    return blend_over(dst_in, encode_output(mix(tint, vec3f(1.0, 1.0, 0.98), 0.70)), a);
}

// Olympic competition barbell (knurled whipping steel shaft, chrome sleeves, IWF color-coded bumper plates & lock collars).
fn draw_olympic_barbell(
    p_asp: vec2f,
    fist_pos: vec2f,
    bar_rot: f32,
    bend_amp: f32,
    chalk_alpha: f32,
    dst_in: vec4f,
) -> vec4f {
    let q = rot2(p_asp - fist_pos, -bar_rot);
    if (abs(q.x) > 0.34 || abs(q.y) > 0.15) {
        return dst_in;
    }
    var out = dst_in;

    // 1. Soft white magnesium lifting-chalk burst cloud puffing out around Trogdor's raised fist on lockout!
    if (chalk_alpha > 0.01) {
        let cn = fbm3(vec2f(q.x * 16.0 + 3.1, q.y * 16.0 - u.time * 1.4));
        let cd = length(q * vec2f(6.5, 9.5));
        let puff = exp(-cd * cd * 1.15) * (0.45 + 0.65 * cn) * chalk_alpha * u.global_fade;
        if (puff > 0.01) {
            out = blend_over(out, encode_output(vec3f(0.96, 0.97, 0.99)), clamp(puff * 0.65, 0.0, 0.72));
        }
    }

    // Parabolic Olympic bar whip bending downward under the heavy loaded sleeves!
    let bar_hw = 0.278;
    let u_b = clamp(abs(q.x) / bar_hw, 0.0, 1.0);
    let qb = vec2f(q.x, q.y - bend_amp * u_b * u_b);
    let ax = abs(qb.x);

    // 2. Knurled chrome steel shaft + wider rotating sleeves + inner collar stops
    let d_shaft = sd_box(qb, vec2f(bar_hw, 0.0080));
    let d_sleeve = max(abs(ax - 0.218) - 0.060, abs(qb.y) - 0.0145);
    let d_stop = max(abs(ax - 0.160) - 0.0055, abs(qb.y) - 0.025);
    let d_metal = min(d_shaft, min(d_sleeve, d_stop));
    let metal_a = (1.0 - smoothstep(-0.0014, 0.0020, d_metal)) * u.global_fade;
    if (metal_a > 0.008) {
        let outline = 1.0 - smoothstep(-0.0036, -0.0008, d_metal);
        let cyl = clamp(0.5 - qb.y / 0.018, 0.0, 1.0);
        let cyl_s = (cyl - 0.74) * 5.0;
        let spec = exp(-(cyl_s * cyl_s));
        // Subtle diamond knurling texture on the grip zones
        let in_knurl = smoothstep(0.055, 0.062, ax) * (1.0 - smoothstep(0.148, 0.155, ax));
        let knurl = (0.86 + 0.14 * sin(qb.x * 520.0) * sin(qb.y * 520.0)) * in_knurl + (1.0 - in_knurl);
        let steel_dark = vec3f(0.24, 0.27, 0.32);
        let steel_hi = vec3f(0.92, 0.95, 0.99);
        var m_col = mix(steel_dark, vec3f(0.64, 0.68, 0.74), cyl) * knurl;
        m_col = mix(m_col, steel_hi, spec * 0.78);
        m_col = mix(m_col, vec3f(0.06, 0.07, 0.09), outline * 0.88);
        out = blend_over(out, encode_output(m_col), metal_a);
    }

    // 3. Four pairs of IWF color-coded Olympic competition bumper plates (25kg Red, 20kg Blue, 15kg Yellow, 10kg Green)
    for (var pi = 0; pi < 4; pi = pi + 1) {
        let pcx = select(
            select(0.220, 0.239, pi == 3),
            select(0.178, 0.200, pi == 1),
            pi < 2,
        );
        let phw = select(
            select(0.0090, 0.0082, pi == 3),
            select(0.0102, 0.0096, pi == 1),
            pi < 2,
        );
        let phh = select(
            select(0.080, 0.072, pi == 3),
            select(0.090, 0.086, pi == 1),
            pi < 2,
        );
        let qp = vec2f(ax - pcx, qb.y);
        let d_plate = sd_box(qp, vec2f(phw - 0.0025, phh - 0.003)) - 0.0025;
        let plate_a = (1.0 - smoothstep(-0.0014, 0.0020, d_plate)) * u.global_fade;
        if (plate_a > 0.008) {
            let outline = 1.0 - smoothstep(-0.0038, -0.0008, d_plate);
            let p_dark = select(
                select(vec3f(0.56, 0.36, 0.01), vec3f(0.02, 0.32, 0.11), pi == 3),
                select(vec3f(0.46, 0.03, 0.05), vec3f(0.03, 0.14, 0.50), pi == 1),
                pi < 2,
            );
            let p_mid = select(
                select(vec3f(0.96, 0.74, 0.06), vec3f(0.08, 0.72, 0.28), pi == 3),
                select(vec3f(0.90, 0.10, 0.14), vec3f(0.09, 0.38, 0.94), pi == 1),
                pi < 2,
            );
            let p_hi = select(
                select(vec3f(1.00, 0.94, 0.52), vec3f(0.56, 0.98, 0.68), pi == 3),
                select(vec3f(1.00, 0.54, 0.52), vec3f(0.54, 0.80, 1.00), pi == 1),
                pi < 2,
            );
            // Cylindrical rubber bumper plate shading + bright upper reflection + silver center hub flange
            let yn = clamp(qp.y / max(phh, 1e-4), -1.0, 1.0);
            let lit_y = clamp(0.56 - 0.44 * yn, 0.0, 1.0);
            let spec_y = (yn + 0.58) * 3.8;
            let top_spec = exp(-(spec_y * spec_y));
            let hub = 1.0 - smoothstep(0.015, 0.020, abs(qp.y));
            var col = mix(p_dark, p_mid, lit_y);
            col = mix(col, p_hi, top_spec * 0.45);
            // Silver steel inner hub flange ring on each competition bumper plate
            col = mix(col, vec3f(0.76, 0.80, 0.86), hub * 0.72);
            // Crisp dark comic ink outline matching Trogdor's art style
            col = mix(col, vec3f(0.05, 0.05, 0.07), outline * 0.92);
            out = blend_over(out, encode_output(col), plate_a);
        }
    }

    // 4. Outer Olympic competition chrome locking collar + clamp lever!
    let d_collar = sd_box(vec2f(ax - 0.257, qb.y), vec2f(0.0075, 0.024));
    let d_lever = sd_box(vec2f(ax - 0.258, qb.y + 0.030), vec2f(0.0038, 0.010));
    let d_lock = min(d_collar, d_lever);
    let lock_a = (1.0 - smoothstep(-0.0014, 0.0020, d_lock)) * u.global_fade;
    if (lock_a > 0.008) {
        let outline = 1.0 - smoothstep(-0.0035, -0.0008, d_lock);
        let c_lit = clamp(0.60 - qb.y * 8.0, 0.15, 1.0);
        var l_col = mix(vec3f(0.32, 0.35, 0.40), vec3f(0.95, 0.97, 1.00), c_lit);
        l_col = mix(l_col, vec3f(0.06, 0.07, 0.09), outline * 0.88);
        out = blend_over(out, encode_output(l_col), lock_a);
    }
    return out;
}

// Classic IWF Olympic hardwood & black-rubber lifting platform with twin theme-colored stage pyro jets!
fn draw_olympic_platform(
    p_asp: vec2f,
    aspect: f32,
    prog: f32,
    dst_in: vec4f,
) -> vec4f {
    var out = dst_in;
    let pc = vec2f(0.67 * aspect, 0.888);
    let q = p_asp - pc;

    // Platform base deck (top surface at y = 0.805 squarely beneath Trogdor's stance!)
    let d_frame = sd_box(q, vec2f(0.345, 0.083));
    let frame_a = (1.0 - smoothstep(-0.0016, 0.0024, d_frame)) * u.global_fade;
    if (frame_a > 0.008) {
        let outline = 1.0 - smoothstep(-0.0045, -0.001, d_frame);
        let d_deck = sd_box(q, vec2f(0.332, 0.072));
        let in_deck = 1.0 - smoothstep(-0.002, 0.001, d_deck);
        let in_wood = (1.0 - smoothstep(0.160, 0.166, abs(q.x))) * in_deck;

        // Heavy black rubber drop zones flanking the oak lifting deck
        let speck = hash21(floor(p_asp * 260.0));
        let rubber = vec3f(0.10, 0.11, 0.13) + vec3f(0.07, 0.07, 0.08) * step(0.86, speck);

        // Warm golden oak hardwood planks with subtle seams & top catchlight
        let plank_y = fract((q.y + 0.08) * 58.0);
        let seam = smoothstep(0.0, 0.08, plank_y) * (1.0 - smoothstep(0.92, 1.0, plank_y));
        let plank_id = floor((q.y + 0.08) * 58.0);
        let grain = 0.86 + 0.14 * hash21(vec2f(plank_id * 3.7, floor(q.x * 22.0)));
        let oak = mix(vec3f(0.34, 0.19, 0.07), vec3f(0.68, 0.44, 0.18), grain) * (0.76 + 0.24 * seam);

        let steel_trim = vec3f(0.28, 0.30, 0.35);
        var col = mix(steel_trim, mix(rubber, oak, in_wood), in_deck);
        // Subtle top-edge highlight + theme firelight bounce on platform edge!
        let top_edge = exp(-abs(q.y + 0.078) * 140.0);
        col = col + (vec3f(0.35, 0.35, 0.38) + theme_fire_tint() * 0.42) * top_edge;
        col = mix(col, vec3f(0.04, 0.04, 0.06), outline * 0.88);
        out = blend_over(out, encode_output(clamp(col, vec3f(0.0), vec3f(1.0))), frame_a);
    }

    // Twin celebratory theme-colored stage pyro flame jets shooting up from both platform corners on lockout!
    let pyro = smoothstep(0.16, 0.32, prog) * (1.0 - smoothstep(0.84, 0.97, prog));
    if (pyro > 0.02) {
        let f_l = local_flame_temp(p_asp, pc + vec2f(-0.305, -0.078), 0.036, 0.24 * pyro, 2.7);
        let f_r = local_flame_temp(p_asp, pc + vec2f(0.305, -0.078), 0.036, 0.24 * pyro, 7.3);
        let ft = max(f_l, f_r);
        if (ft > 0.08) {
            let fv = smoothstep(0.08, 0.34, ft) * pyro * u.global_fade;
            out = blend_over(out, ember_fire_rgb(ft * 1.06), fv);
        }
    }
    return out;
}

// Olympic Weightlifting 3-White-Lights Referee Decision Board (Judge 1 -> Judge 2 -> Judge 3 = GOOD LIFT!).
fn draw_olympic_lights(
    p_asp: vec2f,
    aspect: f32,
    prog: f32,
    dst_in: vec4f,
) -> vec4f {
    let lc = vec2f(0.22 * aspect, 0.835);
    let q = p_asp - lc;
    if (abs(q.x) > 0.26 || abs(q.y) > 0.15) {
        return dst_in;
    }
    var out = dst_in;
    let board_in = smoothstep(0.10, 0.24, prog) * u.global_fade;
    if (board_in <= 0.01) {
        return out;
    }

    let lit0 = smoothstep(0.36, 0.41, prog);
    let lit1 = smoothstep(0.45, 0.50, prog);
    let lit2 = smoothstep(0.54, 0.59, prog);
    let all_three = lit2;

    // 1. Sleek brushed-steel Olympic referee decision housing (high-contrast on both dark & Paper themes!)
    let hw = 0.156;
    let hh = 0.060;
    let d_box = sd_box(q, vec2f(hw - 0.012, hh - 0.012)) - 0.012;
    let box_a = (1.0 - smoothstep(-0.0016, 0.0024, d_box)) * board_in;
    if (box_a > 0.008) {
        let bezel = 1.0 - smoothstep(-0.0085, -0.0015, d_box);
        let outline = 1.0 - smoothstep(-0.0032, -0.0005, d_box);
        let face_grad = clamp(0.55 - q.y * 4.5, 0.15, 1.0);
        let housing = mix(vec3f(0.05, 0.06, 0.08), vec3f(0.13, 0.15, 0.19), face_grad);
        let trim = mix(vec3f(0.42, 0.46, 0.54), vec3f(0.95, 0.98, 1.00), all_three * 0.78);
        var col = mix(housing, trim, bezel * 0.84);
        col = mix(col, vec3f(0.02, 0.02, 0.03), outline * 0.92);
        out = blend_over(out, encode_output(col), box_a);
    }

    // 2. Three large circular referee lamps snapping on pure Olympic WHITE (left -> center -> right)!
    for (var j = 0; j < 3; j = j + 1) {
        let lx = (f32(j) - 1.0) * 0.092;
        let lit_j = select(select(lit1, lit2, j == 2), lit0, j == 0);
        let dl = q - vec2f(lx, 0.0);
        let r = length(dl);
        let lamp_r = 0.034;

        // Luminous pure-white outer bloom halo radiating off each lit judge's lamp!
        if (lit_j > 0.01) {
            let bloom = exp(-(r * r) * 440.0) * lit_j * 0.82 * board_in;
            if (bloom > 0.008) {
                out = blend_over(out, encode_output(vec3f(0.96, 0.98, 1.00)), clamp(bloom, 0.0, 0.92));
            }
        }

        // Recessed chrome lamp bezel + circular glass lens
        let d_ring = abs(r - (lamp_r + 0.0038)) - 0.0030;
        let ring_a = (1.0 - smoothstep(-0.0012, 0.0018, d_ring)) * board_in;
        if (ring_a > 0.008) {
            let ring_col = mix(vec3f(0.32, 0.35, 0.40), vec3f(0.96, 0.98, 1.00), lit_j * 0.88);
            out = blend_over(out, encode_output(ring_col), ring_a);
        }

        let lens_a = (1.0 - smoothstep(lamp_r - 0.002, lamp_r + 0.0018, r)) * board_in;
        if (lens_a > 0.008) {
            // Unlit smoked dark lens with tiny top-left curved glass highlight
            let spec_unlit = exp(-length(dl - vec2f(-0.010, -0.011)) * 90.0);
            let dark_lens = vec3f(0.10, 0.11, 0.14) + vec3f(0.24, 0.26, 0.30) * spec_unlit;
            // Lit pure Olympic WHITE lamp (incandescent center -> crisp luminous silver-white edge)
            let edge_fall = clamp(1.0 - (r / lamp_r) * (r / lamp_r) * 0.16, 0.82, 1.0);
            let white_lens = vec3f(0.98, 0.99, 1.00) * edge_fall;
            let lens_col = mix(dark_lens, white_lens, lit_j);
            out = blend_over(out, encode_output(lens_col), lens_a);
        }
    }
    return out;
}

// Weathered medieval ashlar stone block texture with running-bond mortar joints & firelight bounce.
fn castle_stone_rgb(p_asp: vec2f, fire_glow: f32) -> vec3f {
    let bw = 0.030;
    let bh = 0.017;
    let row = floor(p_asp.y / bh);
    let stagger = (row - floor(row * 0.5) * 2.0) * 0.5;
    let bx = p_asp.x / bw + stagger;
    let by = p_asp.y / bh;
    let cell = vec2f(floor(bx), row);
    let f = vec2f(fract(bx), fract(by));

    // Recessed mortar joints (horizontal + vertical seams)
    let mx = smoothstep(0.0, 0.075, f.x) * (1.0 - smoothstep(0.925, 1.0, f.x));
    let my = smoothstep(0.0, 0.12, f.y) * (1.0 - smoothstep(0.88, 1.0, f.y));
    let block_mask = mx * my;

    // Subtle per-block stone variation + top bevel catchlight
    let h_blk = hash21(cell * 1.7 + vec2f(3.1, 7.9));
    let top_bevel = (1.0 - smoothstep(0.10, 0.34, f.y)) * block_mask;
    let bot_shade = smoothstep(0.68, 0.90, f.y) * block_mask;

    let mortar = vec3f(0.09, 0.10, 0.13);
    let stone_dark = vec3f(0.22, 0.24, 0.29);
    let stone_mid = vec3f(0.34, 0.37, 0.43);
    let stone_hi = vec3f(0.47, 0.50, 0.56);

    var col = mix(stone_dark, stone_mid, 0.30 + 0.70 * h_blk);
    col = mix(col, stone_hi, top_bevel * 0.38);
    col = mix(col, stone_dark * 0.72, bot_shade * 0.42);
    col = mix(mortar, col, block_mask);

    // Theme-matched dragon-fire light bouncing across upper stone faces & top bevels!
    let warm = theme_fire_tint() * fire_glow * (0.38 + 0.62 * top_bevel) * (0.35 + 0.65 * block_mask);
    return encode_output(clamp(col + warm, vec3f(0.0), vec3f(1.0)));
}

// Forged wrought-iron medieval signal brazier (flared ribbed cauldron + tripod stand + glowing coals).
fn draw_iron_brazier(
    p_asp: vec2f,
    base: vec2f,
    lit: f32,
    dst_in: vec4f,
) -> vec4f {
    let q = p_asp - base;
    if (abs(q.x) > 0.048 || q.y < -0.045 || q.y > 0.025) {
        return dst_in;
    }
    var out = dst_in;

    // 1. Tripod wrought-iron legs & central pedestal anchored to stone battlement (q.y in -0.010..+0.012)
    let d_leg_l = sd_seg(q, vec2f(-0.012, -0.010), vec2f(-0.022, 0.010)) - 0.0032;
    let d_leg_r = sd_seg(q, vec2f(0.012, -0.010), vec2f(0.022, 0.010)) - 0.0032;
    let d_stem = sd_box(q - vec2f(0.0, 0.000), vec2f(0.0045, 0.010));
    let d_foot = sd_box(q - vec2f(0.0, 0.009), vec2f(0.025, 0.003));
    let d_stand = min(min(d_leg_l, d_leg_r), min(d_stem, d_foot));

    // 2. Flared trapezoidal wrought-iron fire cauldron (q.y in -0.030..-0.008)
    let bowl_t = clamp((q.y + 0.030) / 0.022, 0.0, 1.0);
    let bowl_hw = mix(0.028, 0.016, bowl_t);
    let d_bowl = max(abs(q.x) - bowl_hw, max(-0.030 - q.y, q.y + 0.008));
    // Thick forged iron top rim lip
    let d_rim = sd_box(q - vec2f(0.0, -0.030), vec2f(0.031, 0.0036));
    let d_iron = min(d_stand, min(d_bowl, d_rim));

    let iron_a = (1.0 - smoothstep(-0.0018, 0.0022, d_iron)) * u.global_fade;
    if (iron_a > 0.008) {
        let rim_spec = (1.0 - smoothstep(-0.003, 0.002, d_rim)) * (0.35 + 0.65 * lit);
        // Glowing ember slats peeking through the vertical iron cage ribs when lit!
        let in_cage = (1.0 - smoothstep(-0.002, 0.001, d_bowl)) * smoothstep(-0.027, -0.023, q.y) * (1.0 - smoothstep(-0.013, -0.009, q.y));
        let rib_wave = abs(sin(q.x * 240.0));
        let slat_open = smoothstep(0.35, 0.72, rib_wave) * in_cage * lit;

        let iron_dark = vec3f(0.08, 0.08, 0.10);
        let iron_hi = vec3f(0.30, 0.27, 0.26);
        var col = mix(iron_dark, iron_hi, rim_spec * 0.65);
        // Theme-matched firelight reflection on iron rim
        col = col + theme_fire_tint() * rim_spec * lit * 0.52;
        var final_rgb = encode_output(clamp(col, vec3f(0.0), vec3f(1.0)));
        if (slat_open > 0.02) {
            let coal_flicker = 0.72 + 0.28 * sin(u.time * 11.0 + base.x * 35.0 + q.x * 90.0);
            final_rgb = mix(final_rgb, ember_fire_rgb(0.95 * coal_flicker), slat_open * 0.92);
        }
        out = blend_over(out, final_rgb, iron_a);
    }

    // 3. Glowing mound of burning embers sitting inside the cauldron lip!
    if (lit > 0.02) {
        let coal_d = length(vec2f(q.x / 0.024, (q.y + 0.032) / 0.009));
        let coal_a = (1.0 - smoothstep(0.65, 1.0, coal_d)) * lit * u.global_fade;
        if (coal_a > 0.01) {
            let glow = 0.85 + 0.30 * sin(u.time * 9.5 + base.x * 22.0 + q.x * 80.0);
            out = blend_over(out, ember_fire_rgb(glow), coal_a);
        }
    }
    return out;
}

// Fluttering crimson-and-gold medieval swallowtail pennant banner on a wrought-iron flagstaff.
fn draw_castle_pennant(
    p_asp: vec2f,
    pole_base: vec2f,
    dir: f32,
    lit: f32,
    seed: f32,
    dst_in: vec4f,
) -> vec4f {
    let q = p_asp - pole_base;
    if (abs(q.x) > 0.085 || q.y < -0.090 || q.y > 0.015) {
        return dst_in;
    }
    var out = dst_in;
    // Iron flagstaff + finial spearhead
    let d_pole = sd_box(q - vec2f(0.0, -0.036), vec2f(0.0022, 0.040));
    let d_finial = length(q - vec2f(0.0, -0.077)) - 0.0045;
    let pole_a = (1.0 - smoothstep(-0.001, 0.002, min(d_pole, d_finial))) * u.global_fade;
    if (pole_a > 0.01) {
        let col = mix(vec3f(0.18, 0.16, 0.18), vec3f(0.95, 0.72, 0.18), 1.0 - smoothstep(-0.076, -0.070, q.y));
        out = blend_over(out, encode_output(col), pole_a);
    }

    // Fluttering swallowtail cloth flag
    let fx = q.x * dir;
    let flag_len = 0.058;
    if (fx >= 0.001 && fx <= flag_len + 0.006) {
        let u_f = clamp(fx / flag_len, 0.0, 1.0);
        let wave = sin(u.time * 6.5 + seed - u_f * 5.2) * 0.006 * u_f;
        let cy = -0.060 + wave;
        let half_h = mix(0.014, 0.004, u_f);
        let notch = (u_f > 0.74) && (abs(q.y - cy) < half_h * (u_f - 0.74) * 3.4);
        let d_flag = max(abs(q.y - cy) - half_h, max(-fx, fx - flag_len));
        let flag_a = select((1.0 - smoothstep(-0.0015, 0.002, d_flag)) * u.global_fade, 0.0, notch);
        if (flag_a > 0.01) {
            let fold = 0.78 + 0.22 * cos(u.time * 6.5 + seed - u_f * 5.2);
            let stripe = 1.0 - smoothstep(0.002, 0.004, abs(q.y - cy));
            let crimson = vec3f(0.68, 0.07, 0.08) * fold * (0.75 + 0.30 * lit);
            let gold = vec3f(0.98, 0.76, 0.16) * fold;
            out = blend_over(out, encode_output(mix(crimson, gold, stripe * 0.85)), flag_a);
        }
    }
    return out;
}

// Medieval castle tower with weathered cut-stone masonry, crenellated battlements & wrought-iron cauldron brazier.
fn draw_castle_tower(
    uv: vec2f,
    aspect: f32,
    tx: f32,
    top_y: f32,
    lit: f32,
    seed: f32,
    sil_col: vec3f,
    dst_in: vec4f,
) -> vec4f {
    var out = dst_in;
    let p_asp = vec2f(uv.x * aspect, uv.y);
    let cx = tx * aspect;
    let tw = 0.056;
    let body_h = max(0.99 - top_y, 0.08);
    let body_cy = top_y + body_h * 0.5;

    // Tower stone shaft + stepped corbelled top crown
    let d_body = sd_box(p_asp - vec2f(cx, body_cy), vec2f(tw, body_h * 0.5));
    let d_corbel = sd_box(p_asp - vec2f(cx, top_y + 0.022), vec2f(tw * 1.12, 0.008));
    let d_crown = sd_box(p_asp - vec2f(cx, top_y + 0.008), vec2f(tw * 1.22, 0.012));
    var d_tower = min(d_body, min(d_corbel, d_crown));

    // 4 chunky stone merlons on top
    for (var m = 0; m < 4; m = m + 1) {
        let mx = cx - tw * 0.94 + f32(m) * (tw * 0.627);
        let d_merlon = sd_box(p_asp - vec2f(mx, top_y - 0.011), vec2f(0.012, 0.013));
        d_tower = min(d_tower, d_merlon);
    }

    let tower_a = (1.0 - smoothstep(-0.0015, 0.0025, d_tower)) * u.global_fade;
    if (tower_a > 0.01) {
        let outline = 1.0 - smoothstep(-0.0045, -0.001, d_tower);
        let rim = exp(-max(p_asp.y - top_y, 0.0) * 14.0) * (0.28 + 0.78 * lit);
        var stone = castle_stone_rgb(p_asp, rim);
        // Subtle tower side cylindrical shading for 3D depth
        let edge_shade = smoothstep(tw * 0.55, tw * 1.18, abs(p_asp.x - cx));
        stone = mix(stone, sil_col, edge_shade * 0.36);

        // Arched glowing medieval arrow-slit windows
        let w1_box = sd_box(p_asp - vec2f(cx, top_y + 0.088), vec2f(0.0085, 0.020));
        let w1_arch = length(p_asp - vec2f(cx, top_y + 0.068)) - 0.0085;
        let w2_box = sd_box(p_asp - vec2f(cx, top_y + 0.168), vec2f(0.0075, 0.017));
        let w2_arch = length(p_asp - vec2f(cx, top_y + 0.151)) - 0.0075;
        let d_win = min(min(w1_box, w1_arch), min(w2_box, w2_arch));
        let win_a = 1.0 - smoothstep(-0.001, 0.0025, d_win);
        let win_col = ember_fire_rgb(0.88 + 0.25 * lit);
        stone = mix(stone, win_col, win_a * 0.92);
        stone = mix(stone, encode_output(vec3f(0.07, 0.07, 0.09)), outline * 0.85);
        out = blend_over(out, stone, tower_a);
    }

    // Sculpted wrought-iron signal cauldron brazier perched above battlements
    out = draw_iron_brazier(p_asp, vec2f(cx, top_y - 0.016), lit, out);

    // Blazing rooftop brazier flame!
    if (lit > 0.02) {
        let f_temp = local_flame_temp(
            p_asp,
            vec2f(cx, top_y - 0.044),
            0.032 * (0.6 + 0.4 * lit),
            0.145 * lit,
            seed,
        );
        if (f_temp > 0.08) {
            let f_vis = smoothstep(0.08, 0.35, f_temp) * lit * u.global_fade;
            let f_rgb = ember_fire_rgb(f_temp * 1.05);
            out = blend_over(out, f_rgb, f_vis);
        }
    }
    return out;
}

@fragment fn fragment(in: Vertex) -> @location(0) vec4f {
    let w = max(u.width, 1.0);
    let h = max(u.height, 1.0);
    let aspect = w / h;
    let p_asp = vec2f(in.uv.x * aspect, in.uv.y);
    let dur = max(u.duration, 0.1);
    let prog = clamp(u.time / dur, 0.0, 1.0);

    // Sample BOTH textures unconditionally in uniform control flow (strict WGSL rule!).
    let fluid_uv = vec2f(clamp(in.uv.x, 0.0, 1.0), clamp(1.0 - in.uv.y, 0.0, 1.0));
    let fluid = textureSample(fluid_tex, fluid_sampler, fluid_uv);

    let dp_hero = vec2f((in.uv.x - u.hero_cx) * aspect, in.uv.y - u.hero_cy);
    let cr = cos(-u.hero_rot);
    let sr = sin(-u.hero_rot);
    let rot_p = vec2f(dp_hero.x * cr - dp_hero.y * sr, dp_hero.x * sr + dp_hero.y * cr);
    let unscaled_x = rot_p.x / max(u.hero_w * u.hero_sx, 1e-4);
    let unscaled_y = rot_p.y / max(u.hero_h * u.hero_sy, 1e-4);
    let flipped_x = select(unscaled_x, -unscaled_x, u.hero_flip > 0.5);
    let hero_uv = vec2f(flipped_x + 0.48, unscaled_y + 0.56);
    let tex_sample = textureSample(hero_tex, hero_sampler, clamp(hero_uv, vec2f(0.0), vec2f(1.0)));

    let sil_col = encode_output(u.silhouette_rgb.xyz);
    var out = vec4f(0.0);

    // ------------------------------------------------------------------
    // Pass 0: Theme-calibrated veil for Tier 1 spectacles (0 for Tier 2/3)
    // ------------------------------------------------------------------
    if (u.veil_alpha > 0.004) {
        let veil_enc = encode_output(u.veil_rgb.xyz);
        out = blend_over(out, veil_enc, u.veil_alpha);
    }

    // ------------------------------------------------------------------
    // Pass 1: Medieval Silhouettes & Fire-Lit Scene Props (All 10 Kinds)
    // ------------------------------------------------------------------
    if (u.kind == 0u) {
        // Scene 0: Thatched-Roof Token Cottages — 7 medieval cottages + blazing straw roof fires!
        let hill_y = 0.855 + 0.014 * sin(in.uv.x * 7.5 + 0.4) + 0.007 * cos(in.uv.x * 16.0);
        let ground_a = smoothstep(hill_y - 0.003, hill_y + 0.004, in.uv.y) * u.global_fade;
        if (ground_a > 0.01) {
            let glow_g = exp(-abs(in.uv.y - hill_y) * 28.0) * 0.25;
            let g_col = sil_col + encode_output(aces_filmic(dragon_fire_hdr(0.72))) * glow_g;
            out = blend_over(out, g_col, ground_a);
        }

        for (var i = 0; i < 7; i = i + 1) {
            let fi = f32(i);
            let cx = (0.08 + fi * 0.12) * aspect;
            let seed = hash21(vec2f(fi * 3.7, 1.9));
            let cw = 0.060 + 0.010 * seed;
            let ch = 0.062 + 0.016 * fract(seed * 5.3);
            let base_y = 0.905;
            let wall_cy = base_y - ch * 0.5;
            let roof_base_y = base_y - ch;
            let roof_h = 0.064 + 0.015 * fract(seed * 8.1);

            let d_wall = sd_box(p_asp - vec2f(cx, wall_cy), vec2f(cw, ch * 0.5));
            let d_roof = sd_roof(p_asp - vec2f(cx, roof_base_y), cw * 1.24, roof_h);
            let chim_x = cx + select(-cw * 0.52, cw * 0.52, i % 2 == 0);
            let d_chim = sd_box(p_asp - vec2f(chim_x, roof_base_y - roof_h * 0.62), vec2f(0.011, 0.028));

            let d_cottage = min(min(d_wall, d_roof), d_chim);
            // Right-to-left ignition wave synced with Trogdor's swoop!
            let ignite_at = 0.08 + (6.0 - fi) * 0.085;
            let burn = smoothstep(ignite_at, ignite_at + 0.14, prog);

            let cot_a = (1.0 - smoothstep(0.0, 0.003, d_cottage)) * u.global_fade;
            if (cot_a > 0.01) {
                var col = sil_col;
                // Warm thatched straw roof sheen + blazing fire rim when ignited
                if (d_roof <= 0.003) {
                    let straw = 0.08 + 0.04 * sin((p_asp.x - cx) * 260.0 + p_asp.y * 80.0);
                    let roof_edge = 1.0 - smoothstep(-0.014, 0.002, d_roof);
                    let fire_rim = encode_output(aces_filmic(dragon_fire_hdr(0.95))) * roof_edge * (0.25 + 0.75 * burn);
                    col = sil_col + vec3f(0.10, 0.06, 0.02) * straw + fire_rim;
                }
                // Warm firelit cottage windows & timber door
                let w1 = sd_box(p_asp - vec2f(cx - cw * 0.42, wall_cy - ch * 0.05), vec2f(0.011, 0.013));
                let w2 = sd_box(p_asp - vec2f(cx + cw * 0.42, wall_cy - ch * 0.05), vec2f(0.011, 0.013));
                let win_m = 1.0 - smoothstep(0.0, 0.003, min(w1, w2));
                let win_col = encode_output(aces_filmic(dragon_fire_hdr(0.86 + 0.25 * burn)));
                col = mix(col, win_col, win_m * 0.92);
                out = blend_over(out, col, cot_a);
            }

            // Blazing roof flames roaring off every ignited thatched cottage!
            if (burn > 0.02) {
                let apex = vec2f(cx, roof_base_y - roof_h * 0.72);
                let f1 = local_flame_temp(p_asp, apex, cw * 0.85, 0.145 * burn, fi * 7.3 + 1.1);
                let f2 = local_flame_temp(
                    p_asp,
                    vec2f(cx - cw * 0.48, roof_base_y - roof_h * 0.35),
                    cw * 0.55,
                    0.105 * burn,
                    fi * 11.1 + 3.7,
                );
                let f3 = local_flame_temp(
                    p_asp,
                    vec2f(cx + cw * 0.46, roof_base_y - roof_h * 0.35),
                    cw * 0.55,
                    0.105 * burn,
                    fi * 13.7 + 5.9,
                );
                let ft = max(f1, max(f2, f3));
                if (ft > 0.08) {
                    let fv = smoothstep(0.08, 0.34, ft) * burn * u.global_fade;
                    let frgb = ember_fire_rgb(ft * 1.02);
                    out = blend_over(out, frgb, fv);
                }
            }
        }
    } else if (u.kind == 1u) {
        // Scene 1: Olympic PR Lift — hardwood lifting platform + whipping loaded Olympic barbell in Trogdor's
        // raised beefy fist + 3 White Judges' Lights ("GOOD LIFT!") while Trogdor spits flames everywhere!
        out = draw_olympic_platform(p_asp, aspect, prog, out);

        // Compute exact screen-space position of Trogdor's raised fist (hero_uv = (0.728, 0.068))!
        let fist_local = vec2f(
            (0.728 - 0.48) * u.hero_w * u.hero_sx,
            (0.068 - 0.56) * u.hero_h * u.hero_sy,
        );
        let fist_rot = rot2(fist_local, u.hero_rot);
        let fist_pos = vec2f(u.hero_cx * aspect, u.hero_cy) + fist_rot;
        // Elastic Olympic bar whip on lockout + steady heavy-load bend!
        let whip_t = clamp((prog - 0.20) * 6.0, 0.0, 1.0);
        let whip_osc = sin(whip_t * 15.7) * exp(-whip_t * 3.8) * 0.014;
        let bend_amp = 0.017 + whip_osc;
        let chalk_a = smoothstep(0.14, 0.24, prog) * (1.0 - smoothstep(0.46, 0.72, prog));
        out = draw_olympic_barbell(p_asp, fist_pos, u.hero_rot * 0.45, bend_amp, chalk_a, out);
    } else if (u.kind == 2u) {
        // Scene 2: Dragon Inferno (5M+) — obsidian volcanic crags + blazing molten crimson-orange magma fissures!
        let ridge = 0.85
            - 0.055 * abs(sin(in.uv.x * 11.0 + 0.6))
            - 0.032 * sin(in.uv.x * 27.0 + 1.3);
        let crag_a = smoothstep(ridge - 0.004, ridge + 0.004, in.uv.y) * u.global_fade;
        if (crag_a > 0.01) {
            let rim = exp(-abs(in.uv.y - ridge) * 48.0);
            let crack_n = abs(fbm3(vec2f(in.uv.x * 14.0, in.uv.y * 18.0)) - 0.5);
            let magma = (1.0 - smoothstep(0.008, 0.038, crack_n)) * smoothstep(ridge, 0.98, in.uv.y);
            let obsidian = encode_output(vec3f(0.035, 0.022, 0.020));
            let lava_col = ember_fire_rgb(0.65 + 0.55 * magma);
            let rim_col = ember_fire_rgb(0.72);
            var rock = mix(obsidian, rim_col, rim * 0.72);
            rock = mix(rock, lava_col, clamp(magma * 1.1, 0.0, 1.0));
            out = blend_over(out, rock, crag_a);
        }
    } else if (u.kind == 3u) {
        // Scene 3: Dragon Reborn — dark medieval stone hearth rim + glowing crimson-orange coal bed + fiery halo!
        let hearth_in = smoothstep(0.04, 0.20, prog) * u.global_fade;
        let coal_c = vec2f(0.72 * aspect, 0.88);
        let coal_d = length(vec2f((p_asp.x - coal_c.x) * 0.44, p_asp.y - coal_c.y));
        let coal_a = (1.0 - smoothstep(0.11, 0.145, coal_d)) * smoothstep(0.76, 0.82, in.uv.y) * hearth_in;
        if (coal_a > 0.01) {
            let embers = fbm3(vec2f(p_asp.x * 26.0, p_asp.y * 26.0 - u.time * 1.6));
            let hot_coal = smoothstep(0.32, 0.74, embers);
            let coal_col = mix(
                encode_output(vec3f(0.06, 0.02, 0.01)),
                ember_fire_rgb(0.38 + 0.72 * hot_coal),
                0.35 + 0.65 * hot_coal,
            );
            out = blend_over(out, coal_col, coal_a);
        }
        // Fiery crimson-orange-gold rebirth halo ring behind Trogdor!
        let halo_c = vec2f(u.hero_cx * aspect, u.hero_cy);
        let halo_r = mix(0.16, 0.32, smoothstep(0.08, 0.62, prog));
        let d_halo = abs(length(p_asp - halo_c) - halo_r);
        let halo_glow = exp(-(d_halo * d_halo) / (0.015 * 0.015)) * hearth_in;
        if (halo_glow > 0.015) {
            let turb = fbm3(vec2f(p_asp.x * 14.0, p_asp.y * 14.0 - u.time * 4.5));
            let h_col = ember_fire_rgb(0.55 + 0.62 * halo_glow * (0.75 + 0.45 * turb));
            out = blend_over(out, h_col, clamp(halo_glow * 0.82, 0.0, 0.90));
        }
    } else if (u.kind == 4u) {
        // Scene 4: Dragon Torch Relay (non-blocking) — 2 medieval stone castle towers!
        let lit_right = smoothstep(0.28, 0.52, prog);
        out = draw_castle_tower(in.uv, aspect, 0.09, 0.58, 1.0, 1.3, sil_col, out);
        out = draw_castle_tower(in.uv, aspect, 0.68, 0.58, lit_right, 4.9, sil_col, out);
    } else if (u.kind == 5u) {
        // Scene 5: Castle Signal Braziers (non-blocking) — medieval stone fortress castle with flanking watchtowers,
        // central portcullis gatehouse keep, cut-stone masonry, fluttering pennants & 7 wrought-iron signal braziers!
        let wall_top = 0.805;
        let keep_cx = 0.35 * aspect;
        let keep_top = 0.728;
        let keep_hw = 0.078;
        let left_tx = 0.08 * aspect;
        let right_tx = 0.62 * aspect;
        let tower_top = 0.745;
        let tower_hw = 0.056;

        // Fluttering crimson-and-gold castle pennants rising behind the flanking watchtowers
        let lit_left = smoothstep(0.51, 0.65, prog);
        let lit_right = smoothstep(0.06, 0.20, prog);
        out = draw_castle_pennant(p_asp, vec2f(left_tx - tower_hw * 0.82, tower_top - 0.015), 1.0, lit_left, 1.2, out);
        out = draw_castle_pennant(p_asp, vec2f(right_tx + tower_hw * 0.82, tower_top - 0.015), -1.0, lit_right, 3.8, out);

        // Compute aggregate dynamic firelight from whichever of the 7 braziers are lit near this pixel
        var fire_bounce = 0.0;
        for (var lb = 0; lb < 7; lb = lb + 1) {
            let flb = f32(lb);
            let lbx = (0.08 + flb * 0.09) * aspect;
            let lby = select(
                select(wall_top - 0.042, keep_top - 0.042, lb == 3),
                tower_top - 0.042,
                lb == 0 || lb == 6,
            );
            let lit_at_l = 0.06 + (6.0 - flb) * 0.075;
            let lit_l = smoothstep(lit_at_l, lit_at_l + 0.14, prog);
            let d_l = length((p_asp - vec2f(lbx, lby)) * vec2f(1.0, 1.35));
            fire_bounce = fire_bounce + exp(-d_l * 7.5) * lit_l * 0.72;
        }
        fire_bounce = clamp(fire_bounce, 0.0, 1.25);

        // 1. Curtain Wall Ramparts connecting the flanking towers (x = 0.08..0.62)
        let wall_w = 0.275 * aspect;
        let d_curtain = sd_box(p_asp - vec2f(keep_cx, 0.905), vec2f(wall_w, 0.100));
        let d_cornice = sd_box(p_asp - vec2f(keep_cx, wall_top + 0.011), vec2f(wall_w + 0.008, 0.008));
        var d_wall = min(d_curtain, d_cornice);
        // Sculpted wide stone merlons along the curtain wall battlements (14 chunky merlons)
        for (var m = 0; m < 14; m = m + 1) {
            let fm = f32(m);
            let mx = (0.112 + fm * 0.0365) * aspect;
            let d_m = sd_box(p_asp - vec2f(mx, wall_top - 0.012), vec2f(0.0155, 0.014));
            d_wall = min(d_wall, d_m);
        }
        let wall_a = (1.0 - smoothstep(-0.0015, 0.0025, d_wall)) * u.global_fade;
        if (wall_a > 0.01) {
            let outline = 1.0 - smoothstep(-0.0045, -0.001, d_wall);
            var w_col = castle_stone_rgb(p_asp, fire_bounce);
            // Dark recessed shadow directly under the corbel cornice ledge
            let under_corbel = exp(-abs(p_asp.y - (wall_top + 0.023)) * 160.0);
            w_col = mix(w_col, encode_output(vec3f(0.07, 0.07, 0.09)), under_corbel * 0.65);

            // Warm torch-lit arched arrow-slit loopholes along the curtain wall
            for (var s = 0; s < 4; s = s + 1) {
                let sx = select(
                    select(0.44, 0.53, s == 3),
                    select(0.17, 0.26, s == 1),
                    s < 2,
                ) * aspect;
                let s_box = sd_box(p_asp - vec2f(sx, wall_top + 0.060), vec2f(0.006, 0.016));
                let s_arch = length(p_asp - vec2f(sx, wall_top + 0.044)) - 0.006;
                let s_a = 1.0 - smoothstep(-0.001, 0.0022, min(s_box, s_arch));
                w_col = mix(w_col, ember_fire_rgb(0.86), s_a * 0.88);
            }
            w_col = mix(w_col, encode_output(vec3f(0.06, 0.06, 0.08)), outline * 0.85);
            out = blend_over(out, w_col, wall_a);
        }

        // 2. Central Royal Gatehouse Keep (rising higher at x = 0.35 with gothic portcullis archway!)
        let d_keep_body = sd_box(p_asp - vec2f(keep_cx, 0.864), vec2f(keep_hw, 0.136));
        let d_keep_corbel = sd_box(p_asp - vec2f(keep_cx, keep_top + 0.018), vec2f(keep_hw * 1.12, 0.008));
        let d_keep_crown = sd_box(p_asp - vec2f(keep_cx, keep_top + 0.005), vec2f(keep_hw * 1.20, 0.011));
        var d_keep = min(d_keep_body, min(d_keep_corbel, d_keep_crown));
        for (var km = 0; km < 5; km = km + 1) {
            let kmx = keep_cx - keep_hw * 0.94 + f32(km) * (keep_hw * 0.47);
            let d_km = sd_box(p_asp - vec2f(kmx, keep_top - 0.013), vec2f(0.013, 0.013));
            d_keep = min(d_keep, d_km);
        }
        let keep_a = (1.0 - smoothstep(-0.0015, 0.0025, d_keep)) * u.global_fade;
        if (keep_a > 0.01) {
            let outline = 1.0 - smoothstep(-0.0048, -0.001, d_keep);
            var k_col = castle_stone_rgb(p_asp, fire_bounce * 1.08);
            // Subtle stone buttress edge shading
            let buttress = smoothstep(keep_hw * 0.65, keep_hw * 1.15, abs(p_asp.x - keep_cx));
            k_col = mix(k_col, sil_col, buttress * 0.30);

            // Twin glowing lancet windows above the gatehouse arch
            let lw1 = min(
                sd_box(p_asp - vec2f(keep_cx - 0.032, keep_top + 0.056), vec2f(0.007, 0.015)),
                length(p_asp - vec2f(keep_cx - 0.032, keep_top + 0.041)) - 0.007,
            );
            let lw2 = min(
                sd_box(p_asp - vec2f(keep_cx + 0.032, keep_top + 0.056), vec2f(0.007, 0.015)),
                length(p_asp - vec2f(keep_cx + 0.032, keep_top + 0.041)) - 0.007,
            );
            let lw_a = 1.0 - smoothstep(-0.001, 0.0022, min(lw1, lw2));
            k_col = mix(k_col, ember_fire_rgb(0.95), lw_a * 0.92);

            // Grand Gothic arched castle gateway + wrought-iron portcullis grate over glowing hearth interior!
            let gate_c = vec2f(keep_cx, 0.918);
            let gq = p_asp - gate_c;
            let d_gate_rect = sd_box(gq - vec2f(0.0, 0.040), vec2f(0.036, 0.044));
            let d_gate_arch = length(vec2f(gq.x, gq.y + 0.002)) - 0.036;
            let d_gate = min(d_gate_rect, d_gate_arch);
            let gate_rim = (1.0 - smoothstep(-0.002, 0.008, d_gate)) * smoothstep(-0.003, 0.001, d_gate);
            let gate_in = 1.0 - smoothstep(-0.002, 0.0015, d_gate);
            // Carved stone arch voussoir ring around gateway
            k_col = mix(k_col, encode_output(vec3f(0.54, 0.54, 0.58)), gate_rim * 0.55);
            if (gate_in > 0.01) {
                let inner_glow = 0.52 + 0.45 * (1.0 - clamp(length(gq * vec2f(14.0, 10.0)), 0.0, 1.0));
                var g_rgb = ember_fire_rgb(inner_glow * (0.75 + 0.35 * fire_bounce));
                // Wrought-iron portcullis vertical & horizontal grate bars
                let vbar = abs(fract((gq.x + 0.006) * 84.0) - 0.5);
                let hbar = abs(fract((gq.y + 0.008) * 64.0) - 0.5);
                let bar_mask = max(
                    1.0 - smoothstep(0.08, 0.16, vbar),
                    1.0 - smoothstep(0.07, 0.15, hbar),
                );
                g_rgb = mix(g_rgb, encode_output(vec3f(0.06, 0.06, 0.08)), bar_mask * 0.90);
                k_col = mix(k_col, g_rgb, gate_in);
            }

            k_col = mix(k_col, encode_output(vec3f(0.06, 0.06, 0.08)), outline * 0.86);
            out = blend_over(out, k_col, keep_a);
        }

        // 3. Left & Right Flanking Corner Watchtowers (framing the fortress cleanly!)
        for (var ti = 0; ti < 2; ti = ti + 1) {
            let tcx = select(right_tx, left_tx, ti == 0);
            let d_t_body = sd_box(p_asp - vec2f(tcx, 0.872), vec2f(tower_hw, 0.128));
            let d_t_corbel = sd_box(p_asp - vec2f(tcx, tower_top + 0.018), vec2f(tower_hw * 1.14, 0.008));
            let d_t_crown = sd_box(p_asp - vec2f(tcx, tower_top + 0.005), vec2f(tower_hw * 1.24, 0.011));
            var d_t = min(d_t_body, min(d_t_corbel, d_t_crown));
            for (var tm = 0; tm < 4; tm = tm + 1) {
                let tmx = tcx - tower_hw * 0.94 + f32(tm) * (tower_hw * 0.627);
                let d_tm = sd_box(p_asp - vec2f(tmx, tower_top - 0.013), vec2f(0.012, 0.013));
                d_t = min(d_t, d_tm);
            }
            let t_a = (1.0 - smoothstep(-0.0015, 0.0025, d_t)) * u.global_fade;
            if (t_a > 0.01) {
                let outline = 1.0 - smoothstep(-0.0045, -0.001, d_t);
                var t_col = castle_stone_rgb(p_asp, fire_bounce * 1.05);
                let t_shade = smoothstep(tower_hw * 0.55, tower_hw * 1.20, abs(p_asp.x - tcx));
                t_col = mix(t_col, sil_col, t_shade * 0.34);
                // Glowing arched watchtower arrow-slit window
                let tw_win = min(
                    sd_box(p_asp - vec2f(tcx, tower_top + 0.068), vec2f(0.0075, 0.019)),
                    length(p_asp - vec2f(tcx, tower_top + 0.049)) - 0.0075,
                );
                let tw_a = 1.0 - smoothstep(-0.001, 0.0022, tw_win);
                t_col = mix(t_col, ember_fire_rgb(0.92), tw_a * 0.92);
                t_col = mix(t_col, encode_output(vec3f(0.06, 0.06, 0.08)), outline * 0.86);
                out = blend_over(out, t_col, t_a);
            }
        }

        // 4. Seven sculpted wrought-iron signal cauldron braziers lighting sequentially right-to-left!
        for (var b = 0; b < 7; b = b + 1) {
            let fb = f32(b);
            let bx = (0.08 + fb * 0.09) * aspect;
            let by = select(
                select(wall_top - 0.018, keep_top - 0.020, b == 3),
                tower_top - 0.020,
                b == 0 || b == 6,
            );
            let lit_at = 0.06 + (6.0 - fb) * 0.075;
            let lit = smoothstep(lit_at, lit_at + 0.14, prog);
            out = draw_iron_brazier(p_asp, vec2f(bx, by), lit, out);
            if (lit > 0.02) {
                let ft = local_flame_temp(
                    p_asp,
                    vec2f(bx, by - 0.032),
                    0.028,
                    0.132 * lit,
                    fb * 4.7 + 2.1,
                );
                if (ft > 0.08) {
                    let fv = smoothstep(0.08, 0.34, ft) * lit * u.global_fade;
                    out = blend_over(out, ember_fire_rgb(ft * 1.05), fv);
                }
            }
        }
    } else if (u.kind == 6u) {
        // Scene 6: Dragon's Token Hoard (non-blocking) — stacked 24k gold bullion bars, stamped coins & faceted gems!
        let hc = vec2f(0.57 * aspect, 0.855);

        // Layer 0: Grounded dark-gold coin core bed & subtle warm firelight aura
        let bed_rel = p_asp - (hc + vec2f(0.0, 0.008));
        let bed_d = length(vec2f(bed_rel.x / 0.21, min(bed_rel.y, 0.0) / 0.108));
        let bed_cut = 1.0 - smoothstep(0.0, 0.018, bed_rel.y);
        let aura_a = exp(-bed_d * bed_d * 3.0) * (1.0 - smoothstep(0.0, 0.05, bed_rel.y)) * 0.18 * u.global_fade;
        if (aura_a > 0.005) {
            out = blend_over(out, ember_fire_rgb(0.92), aura_a);
        }
        let bed_a = (1.0 - smoothstep(0.84, 0.98, bed_d)) * bed_cut * u.global_fade;
        if (bed_a > 0.01) {
            let bed_tex = 0.5 + 0.5 * sin(p_asp.x * 165.0 + sin(p_asp.y * 120.0)) * cos(p_asp.y * 165.0);
            let bed_col = mix(vec3f(0.28, 0.14, 0.01), vec3f(0.68, 0.40, 0.02), bed_tex * 0.65);
            out = blend_over(out, encode_output(bed_col), bed_a * 0.90);
        }

        // Layer 1: Back-tier gold coin clusters forming the rear slope of the hoard
        out = draw_gold_coin(p_asp, hc + vec2f(-0.175, -0.026), 0.022, 0.013, -0.18, 1.1, out);
        out = draw_gold_coin(p_asp, hc + vec2f(-0.145, -0.056), 0.023, 0.014, 0.12, 2.3, out);
        out = draw_gold_coin(p_asp, hc + vec2f(-0.105, -0.088), 0.024, 0.014, -0.10, 3.5, out);
        out = draw_gold_coin(p_asp, hc + vec2f(-0.055, -0.114), 0.024, 0.015, 0.16, 4.7, out);
        out = draw_gold_coin(p_asp, hc + vec2f(0.005, -0.126), 0.025, 0.015, -0.08, 5.9, out);
        out = draw_gold_coin(p_asp, hc + vec2f(0.062, -0.112), 0.024, 0.014, 0.14, 7.1, out);
        out = draw_gold_coin(p_asp, hc + vec2f(0.115, -0.084), 0.023, 0.014, -0.15, 8.3, out);
        out = draw_gold_coin(p_asp, hc + vec2f(0.158, -0.048), 0.022, 0.013, 0.20, 9.5, out);
        out = draw_gold_coin(p_asp, hc + vec2f(0.188, -0.018), 0.021, 0.012, -0.12, 10.7, out);

        // Layer 2: Rear-tier stacked 24k gold bullion ingots
        out = draw_gold_bar(p_asp, hc + vec2f(-0.092, -0.064), 0.058, 0.021, -0.16, 1.4, out);
        out = draw_gold_bar(p_asp, hc + vec2f(0.088, -0.062), 0.058, 0.021, 0.18, 2.8, out);
        out = draw_gold_bar(p_asp, hc + vec2f(-0.004, -0.098), 0.062, 0.022, -0.04, 4.2, out);

        // Layer 3: Mid-tier stamped gold coins cascading across the bullion slopes
        out = draw_gold_coin(p_asp, hc + vec2f(-0.195, -0.004), 0.023, 0.013, 0.14, 11.2, out);
        out = draw_gold_coin(p_asp, hc + vec2f(-0.152, -0.024), 0.024, 0.014, -0.14, 12.4, out);
        out = draw_gold_coin(p_asp, hc + vec2f(-0.112, -0.036), 0.024, 0.014, 0.08, 13.6, out);
        out = draw_gold_coin(p_asp, hc + vec2f(-0.058, -0.072), 0.025, 0.015, -0.11, 14.8, out);
        out = draw_gold_coin(p_asp, hc + vec2f(0.052, -0.074), 0.025, 0.015, 0.15, 16.0, out);
        out = draw_gold_coin(p_asp, hc + vec2f(0.128, -0.042), 0.024, 0.014, -0.09, 17.2, out);
        out = draw_gold_coin(p_asp, hc + vec2f(0.168, -0.014), 0.023, 0.013, 0.18, 18.4, out);

        // Layer 4: Hero foreground pyramid of stacked 24k gold bullion bars
        out = draw_gold_bar(p_asp, hc + vec2f(-0.118, -0.016), 0.064, 0.023, 0.06, 5.6, out);
        out = draw_gold_bar(p_asp, hc + vec2f(0.006, -0.018), 0.066, 0.024, -0.03, 7.0, out);
        out = draw_gold_bar(p_asp, hc + vec2f(0.126, -0.014), 0.062, 0.022, -0.08, 8.4, out);
        out = draw_gold_bar(p_asp, hc + vec2f(-0.056, -0.052), 0.064, 0.023, -0.07, 9.8, out);
        out = draw_gold_bar(p_asp, hc + vec2f(0.068, -0.050), 0.064, 0.023, 0.09, 11.2, out);

        // Layer 5: Faceted glistening gems nestled into the gold bars & coins!
        // Gem palettes (linear RGB: deep shadow, vivid jewel midtone, luminous specular highlight)
        let ruby_d = vec3f(0.32, 0.01, 0.04);
        let ruby_m = vec3f(0.92, 0.06, 0.16);
        let ruby_h = vec3f(1.00, 0.56, 0.62);

        let em_d = vec3f(0.01, 0.22, 0.08);
        let em_m = vec3f(0.04, 0.78, 0.30);
        let em_h = vec3f(0.56, 1.00, 0.72);

        let sap_d = vec3f(0.02, 0.08, 0.38);
        let sap_m = vec3f(0.08, 0.38, 0.96);
        let sap_h = vec3f(0.58, 0.84, 1.00);

        let ame_d = vec3f(0.22, 0.04, 0.38);
        let ame_m = vec3f(0.62, 0.18, 0.94);
        let ame_h = vec3f(0.88, 0.66, 1.00);

        // Centerpiece brilliant-cut Diamond crowning the top of the gold bar pyramid!
        out = draw_diamond(p_asp, hc + vec2f(0.004, -0.118), 0.036, -0.10, 1.3, out);
        // Second glistening brilliant-cut Diamond resting on the left slope
        out = draw_diamond(p_asp, hc + vec2f(-0.148, -0.046), 0.027, 0.24, 3.9, out);
        // Blazing Rubies (emerald-cut)
        out = draw_gem(p_asp, hc + vec2f(0.118, -0.084), 0.024, 0.028, 0.26, ruby_d, ruby_m, ruby_h, 2.1, out);
        out = draw_gem(p_asp, hc + vec2f(-0.072, -0.016), 0.021, 0.024, -0.32, ruby_d, ruby_m, ruby_h, 5.4, out);
        // Vivid Emeralds (emerald-cut)
        out = draw_gem(p_asp, hc + vec2f(-0.098, -0.094), 0.025, 0.029, -0.22, em_d, em_m, em_h, 3.2, out);
        out = draw_gem(p_asp, hc + vec2f(0.078, -0.012), 0.022, 0.025, 0.22, em_d, em_m, em_h, 6.7, out);
        // Royal Sapphires
        out = draw_gem(p_asp, hc + vec2f(0.056, -0.094), 0.021, 0.025, -0.18, sap_d, sap_m, sap_h, 4.5, out);
        out = draw_gem(p_asp, hc + vec2f(-0.010, -0.048), 0.022, 0.026, 0.14, sap_d, sap_m, sap_h, 7.8, out);
        // Regal Amethyst
        out = draw_gem(p_asp, hc + vec2f(0.168, -0.040), 0.020, 0.023, -0.26, ame_d, ame_m, ame_h, 8.9, out);

        // Layer 6: Foreground spilled & stacked stamped gold coins resting cleanly in front
        out = draw_gold_coin(p_asp, hc + vec2f(-0.224, 0.010), 0.023, 0.013, -0.08, 20.1, out);
        out = draw_gold_coin(p_asp, hc + vec2f(-0.180, 0.012), 0.025, 0.014, 0.10, 21.3, out);
        out = draw_gold_coin(p_asp, hc + vec2f(-0.132, 0.014), 0.026, 0.015, -0.06, 22.5, out);
        out = draw_gold_coin(p_asp, hc + vec2f(-0.088, 0.008), 0.025, 0.014, 0.14, 23.7, out);
        out = draw_gold_coin(p_asp, hc + vec2f(-0.036, 0.015), 0.026, 0.015, -0.10, 24.9, out);
        out = draw_gold_coin(p_asp, hc + vec2f(0.022, 0.012), 0.026, 0.015, 0.08, 26.1, out);
        out = draw_gold_coin(p_asp, hc + vec2f(0.056, 0.016), 0.024, 0.014, -0.12, 27.3, out);
        out = draw_gold_coin(p_asp, hc + vec2f(0.118, 0.012), 0.025, 0.014, 0.09, 28.5, out);
        out = draw_gold_coin(p_asp, hc + vec2f(0.172, 0.014), 0.024, 0.014, -0.15, 29.7, out);
        out = draw_gold_coin(p_asp, hc + vec2f(0.214, 0.008), 0.022, 0.013, 0.12, 30.9, out);

        // Layer 7: Glistening diamond, gem & gold bullion sparkle starbursts!
        out = draw_sparkle(p_asp, hc + vec2f(-0.008, -0.138), 1.15, vec3f(0.84, 0.96, 1.00), 0.4, out);
        out = draw_sparkle(p_asp, hc + vec2f(-0.156, -0.062), 0.88, vec3f(0.88, 0.98, 1.00), 2.1, out);
        out = draw_sparkle(p_asp, hc + vec2f(0.110, -0.100), 0.92, vec3f(1.00, 0.62, 0.68), 3.7, out);
        out = draw_sparkle(p_asp, hc + vec2f(-0.106, -0.110), 0.92, vec3f(0.62, 1.00, 0.78), 5.2, out);
        out = draw_sparkle(p_asp, hc + vec2f(0.048, -0.108), 0.80, vec3f(0.66, 0.88, 1.00), 1.5, out);
        out = draw_sparkle(p_asp, hc + vec2f(0.032, -0.028), 0.84, vec3f(1.00, 0.92, 0.46), 4.4, out);
        out = draw_sparkle(p_asp, hc + vec2f(-0.072, -0.064), 0.82, vec3f(1.00, 0.92, 0.46), 6.1, out);
    } else if (u.kind == 7u) {
        // Scene 7: Dragon's Hearth Reign (non-blocking) — medieval iron-trimmed heraldic heater shield + twin plumes!
        let sc = vec2f(0.63 * aspect, 0.62);
        let q = p_asp - sc;
        let taper = clamp((q.y + 0.08) / 0.19, 0.0, 1.0);
        let half_w = mix(0.082, 0.008, taper * taper);
        let in_y = q.y >= -0.095 && q.y <= 0.115;
        let d_edge = max(abs(q.x) - half_w, max(-0.095 - q.y, q.y - 0.115));
        let shield_a = (1.0 - smoothstep(0.0, 0.004, d_edge)) * u.global_fade;
        if (shield_a > 0.01 && in_y) {
            let border = 1.0 - smoothstep(-0.015, -0.002, d_edge);
            let d_v = min(
                sd_seg(q, vec2f(-0.044, -0.032), vec2f(0.0, 0.048)),
                sd_seg(q, vec2f(0.0, 0.048), vec2f(0.044, -0.032)),
            );
            let v_glow = 1.0 - smoothstep(0.008, 0.015, d_v);
            let iron_trim = vec3f(0.42, 0.34, 0.28);
            let gold_v = ember_fire_rgb(1.02);
            var s_col = mix(sil_col, encode_output(iron_trim), border * 0.78);
            s_col = mix(s_col, gold_v, v_glow * 0.96);
            out = blend_over(out, s_col, shield_a);
        }
        // Twin blazing dragon-fire plumes framing left and right flanks of the shield!
        let f_l = local_flame_temp(p_asp, sc + vec2f(-0.095, 0.085), 0.034, 0.20, 3.1);
        let f_r = local_flame_temp(p_asp, sc + vec2f(0.095, 0.085), 0.034, 0.20, 7.4);
        let ft = max(f_l, f_r);
        if (ft > 0.08) {
            let fv = smoothstep(0.08, 0.34, ft) * u.global_fade;
            out = blend_over(out, ember_fire_rgb(ft * 1.04), fv);
        }
    } else if (u.kind == 8u) {
        // Scene 8: Burninator's Hearth Draft (non-blocking) — wrought-iron hearth grate + glowing coals + updraft!
        let gc = vec2f(0.63 * aspect, 0.78);
        let d_frame = sd_box(p_asp - gc, vec2f(0.118, 0.044));
        let d_inner = sd_box(p_asp - gc, vec2f(0.102, 0.030));
        let coal_a = (1.0 - smoothstep(0.0, 0.004, d_inner)) * u.global_fade;
        if (coal_a > 0.01) {
            let coals = fbm3(vec2f(p_asp.x * 32.0, p_asp.y * 32.0 - u.time * 2.5));
            let c_col = ember_fire_rgb(0.45 + 0.72 * coals);
            out = blend_over(out, c_col, coal_a * 0.96);
        }
        var d_bars = max(d_frame, -d_inner);
        for (var k = 0; k < 6; k = k + 1) {
            let bx = gc.x - 0.084 + f32(k) * 0.0336;
            d_bars = min(d_bars, sd_box(p_asp - vec2f(bx, gc.y), vec2f(0.006, 0.044)));
        }
        let bar_a = (1.0 - smoothstep(0.0, 0.003, d_bars)) * u.global_fade;
        if (bar_a > 0.01) {
            out = blend_over(out, sil_col, bar_a);
        }
        // Energetic upward thermal dragon-fire draft licking straight out of the hearth grate!
        let f1 = local_flame_temp(p_asp, gc + vec2f(-0.056, -0.025), 0.040, 0.22, 1.8);
        let f2 = local_flame_temp(p_asp, gc + vec2f(0.0, -0.028), 0.048, 0.27, 4.4);
        let f3 = local_flame_temp(p_asp, gc + vec2f(0.056, -0.025), 0.040, 0.22, 8.2);
        let ft = max(f2, max(f1, f3));
        if (ft > 0.08) {
            let fv = smoothstep(0.08, 0.34, ft) * u.global_fade;
            out = blend_over(out, ember_fire_rgb(ft * 1.04), fv);
        }
    } else if (u.kind == 9u) {
        // Scene 9: Forge Bellows Reignited (non-blocking) — medieval blacksmith horn anvil + glowing coals!
        let ac = vec2f(0.62 * aspect, 0.76);
        let coal_d = length(vec2f((p_asp.x - ac.x) * 0.56, p_asp.y - (ac.y + 0.046)));
        let coal_a = (1.0 - smoothstep(0.050, 0.090, coal_d)) * u.global_fade;
        if (coal_a > 0.01) {
            let coals = fbm3(vec2f(p_asp.x * 28.0, p_asp.y * 28.0 - u.time * 2.0));
            out = blend_over(out, ember_fire_rgb(0.45 + 0.65 * coals), coal_a * 0.88);
        }
        // Crisp medieval blacksmith horn anvil (rendered bold & unmistakable!)
        let d_face = sd_box(p_asp - (ac + vec2f(0.016, -0.020)), vec2f(0.076, 0.019));
        let d_horn = sd_seg(p_asp, ac + vec2f(-0.054, -0.022), ac + vec2f(-0.122, -0.012)) - 0.013;
        let d_waist = sd_box(p_asp - (ac + vec2f(0.014, 0.014)), vec2f(0.036, 0.024));
        let d_foot = sd_box(p_asp - (ac + vec2f(0.014, 0.042)), vec2f(0.074, 0.014));
        let d_anvil = min(min(d_face, d_horn), min(d_waist, d_foot));
        let anvil_a = (1.0 - smoothstep(0.0, 0.003, d_anvil)) * u.global_fade;
        if (anvil_a > 0.01) {
            let top_rim = exp(-abs(p_asp.y - (ac.y - 0.038)) * 80.0);
            let anvil_col = sil_col + ember_fire_rgb(0.95) * top_rim * 0.75;
            out = blend_over(out, anvil_col, anvil_a);
        }
        // Sharp forge re-ignition flame burst right off the anvil face!
        let f_anvil = local_flame_temp(p_asp, ac + vec2f(0.0, -0.038), 0.042, 0.145, 6.2);
        if (f_anvil > 0.08) {
            let fv = smoothstep(0.08, 0.34, f_anvil) * u.global_fade;
            out = blend_over(out, ember_fire_rgb(f_anvil * 1.08), fv);
        }
    }

    // ------------------------------------------------------------------
    // Pass 2: Real 2D GPU Navier-Stokes Dragon Flamethrower + Jaw Core + Shockwave + Embers
    // ------------------------------------------------------------------
    let p_h = vec2f((in.uv.x - u.snout_x) * aspect, in.uv.y - u.snout_y);
    let dir = vec2f(u.aim_dir_x, u.aim_dir_y);
    let axial = dot(p_h, dir);
    let dist_snout = length(p_h);

    var hdr = vec3f(0.0);
    var fire_alpha = 0.0;

    // 1. Simulated Navier-Stokes fire field rendered via pure Planckian blackbody dragon fire!
    let temp = max(fluid.x, 0.0);
    let fuel = max(fluid.y, 0.0);
    let eff_temp = temp + fuel * 0.26;
    let fuel_vis = tanh(min(6.5 * fuel, 20.0));
    let thermal_vis = smoothstep(0.15, 0.36, eff_temp);
    let sim_vis = clamp(max(thermal_vis, fuel_vis * smoothstep(0.09, 0.26, temp)), 0.0, 1.0);
    let jet_vis = sim_vis * u.global_fade;
    if (jet_vis > 0.004) {
        hdr = hdr + dragon_fire_hdr(eff_temp) * jet_vis;
        fire_alpha = clamp(max(fire_alpha, jet_vis * 0.98), 0.0, 1.0);
    }

    // 2. Razor-tight jaw ignition core right at Trogdor's snout!
    if (u.jet_power > 0.01) {
        let tight_core = exp(-dist_snout * dist_snout * 1850.0) * u.jet_power;
        let forward_mask = smoothstep(-0.015, 0.025, axial);
        let ign = tight_core * (0.35 + 0.65 * forward_mask) * u.global_fade;
        if (ign > 0.01) {
            hdr = hdr + dragon_fire_hdr(1.38) * ign * 1.15;
            fire_alpha = clamp(max(fire_alpha, ign * 0.95), 0.0, 1.0);
        }
    }

    // 3. Crisp blazing orange-gold heat-ring shockwave on roar bursts!
    if (u.shockwave > 0.001 && u.shockwave < 1.0) {
        let ring_r = mix(0.025, 0.44, safe_pow(u.shockwave, 0.72));
        let ring_w = mix(0.008, 0.003, u.shockwave);
        let d_ring = abs(dist_snout - ring_r);
        let ring = exp(-(d_ring * d_ring) / max(ring_w * ring_w, 1e-6))
            * (1.0 - smoothstep(0.45, 1.0, u.shockwave));
        let hemi = smoothstep(-0.35, 0.35, axial / max(dist_snout, 1e-4));
        let ring_strength = ring * (0.35 + 0.65 * hemi) * 0.68 * u.global_fade;
        if (ring_strength > 0.01) {
            hdr = hdr + dragon_fire_hdr(0.92) * ring_strength * 1.35;
            fire_alpha = clamp(fire_alpha + ring_strength * 0.75, 0.0, 1.0);
        }
    }

    // 4. Swirling rising dragon-fire ember sparks!
    if (u.ember_alpha > 0.01) {
        for (var layer = 0; layer < 2; layer = layer + 1) {
            let scale = select(14.0, 22.0, layer == 1);
            let speed_y = select(1.15, 1.75, layer == 1);
            let drift_x = select(0.55, 0.85, layer == 1);
            let ep = vec2f(
                in.uv.x * aspect * scale + u.time * drift_x + f32(layer) * 4.3,
                in.uv.y * scale + u.time * speed_y,
            );
            let cell = floor(ep);
            let local = fract(ep);
            let rnd = hash21(cell + vec2f(f32(layer) * 19.7, 3.1));
            if (rnd > 0.68) {
                let rnd2 = hash21(cell + vec2f(7.3, 17.9));
                let cx = 0.2 + 0.6 * rnd2 + sin(u.time * 3.8 + rnd * 19.0) * 0.14;
                let cy = 0.2 + 0.6 * fract(rnd * 7.13);
                let d = length(local - vec2f(cx, cy));
                let radius = mix(0.025, 0.055, fract(rnd * 13.7));
                let spark = exp(-(d * d) / max(radius * radius, 1e-5));
                let twinkle = 0.55 + 0.45 * sin(u.time * 11.0 + rnd * 41.0);
                // Confine Tier 2/3 flourish sparks to active vignette region so workspace stays clean!
                let zone = select(
                    smoothstep(0.38, 0.55, in.uv.y),
                    1.0,
                    u.kind < 4u,
                );
                let s_val = spark * twinkle * u.ember_alpha * zone * select(0.92, 0.62, layer == 1);
                if (s_val > 0.01) {
                    hdr = hdr + dragon_fire_hdr(0.98 + 0.35 * rnd2) * s_val * 1.25;
                    fire_alpha = clamp(fire_alpha + s_val * 0.88, 0.0, 1.0);
                }
            }
        }
    }

    if (fire_alpha > 0.004) {
        let fire_rgb = encode_output(aces_filmic(hdr));
        out = blend_over(out, fire_rgb, fire_alpha);
    }

    // ------------------------------------------------------------------
    // Pass 3: High-Res GPU-Textured Hero Trogdor + Dynamic Firelight Rim Lighting
    // ------------------------------------------------------------------
    let in_sprite = hero_uv.x >= 0.0 && hero_uv.x <= 1.0 && hero_uv.y >= 0.0 && hero_uv.y <= 1.0;

    if (in_sprite && u.hero_alpha > 0.005) {
        let sa_hero = clamp(tex_sample.a * u.hero_alpha, 0.0, 1.0);
        if (sa_hero > 0.005) {
            var hero_lin = srgb_to_linear(tex_sample.rgb);

            // Warm orange-gold dragon firelight rim bounce across his emerald scales!
            if (u.jet_power > 0.02) {
                let snout_bounce = exp(-dist_snout * dist_snout * 14.0) * min(u.jet_power, 1.35);
                let snout_side = 1.0 - smoothstep(0.08, 0.62, hero_uv.x);
                let luma_hero = dot(hero_lin, vec3f(0.299, 0.587, 0.114));
                let scale_mask = smoothstep(0.012, 0.06, luma_hero);
                let rim_col = aces_filmic(dragon_fire_hdr(0.96));
                hero_lin = hero_lin + rim_col * snout_bounce * snout_side * scale_mask * 0.48;
            }

            let hero_enc = encode_output(hero_lin);
            out = blend_over(out, hero_enc, sa_hero);
        }
    }

    // Comic bicep-flex golden motion-accent arcs beside Trogdor's raised beefy arm!
    if (u.flex_accent > 0.01) {
        let p_arc = hero_uv;
        let d1 = min(
            sd_seg(p_arc, vec2f(0.84, 0.04), vec2f(0.90, 0.09)),
            sd_seg(p_arc, vec2f(0.90, 0.09), vec2f(0.92, 0.17)),
        );
        let d2 = min(
            sd_seg(p_arc, vec2f(0.89, 0.02), vec2f(0.95, 0.08)),
            sd_seg(p_arc, vec2f(0.95, 0.08), vec2f(0.97, 0.16)),
        );
        let d = min(d1, d2);
        let stroke_a = (1.0 - smoothstep(0.005, 0.012, d)) * u.flex_accent * u.hero_alpha;
        if (stroke_a > 0.01) {
            let arc_col = encode_output(aces_filmic(dragon_fire_hdr(1.12)));
            out = blend_over(out, arc_col, stroke_a);
        }
    }

    // Foreground Pass: Olympic 3-White-Lights Referee Decision Board rendered crisp ABOVE flames!
    if (u.kind == 1u) {
        out = draw_olympic_lights(p_asp, aspect, prog, out);
    }

    if (out.w <= 0.002) {
        return vec4f(0.0);
    }

    return vec4f(out.xyz * out.w, out.w);
}
"#;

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

    fn rel_luma(c: Color) -> f32 {
        fn lin(v: f32) -> f32 {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
    }

    fn contrast(a: Color, b: Color) -> f32 {
        let la = rel_luma(a);
        let lb = rel_luma(b);
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    #[test]
    fn all_ten_celebrations_have_unique_slugs_and_roundtrip() {
        let mut seen = std::collections::BTreeSet::new();
        for kind in CelebrationKind::ALL {
            assert!(
                seen.insert(kind.slug()),
                "duplicate slug for {:?}",
                kind.slug()
            );
            assert_eq!(CelebrationKind::from_slug(kind.slug()), Some(kind));
            assert!(!kind.title().is_empty());
            assert!(!kind.trigger_hint().is_empty());
            let sample = kind.sample_preview_payload();
            assert!(!sample.headline.is_empty());
            assert!(!sample.detail.is_empty());
            assert!(!sample.badge.is_empty());
        }
        assert_eq!(seen.len(), 10);
        assert_eq!(CelebrationKind::from_slug("unknown-kind"), None);
    }

    #[test]
    fn startup_settle_blocks_milestone_storm_until_settled() {
        let t0 = Instant::now();
        let mut st = CelebrationState::new(t0);
        assert!(!st.is_settled());
        assert!(!st.is_active());
        assert!(!st.is_animating());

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
    fn uniform_layout_scene_poses_and_five_theme_aaa_contrast() {
        assert_eq!(std::mem::size_of::<CelebrationUniform>(), 144);
        assert_eq!(std::mem::size_of::<CelebrationUniform>() % 16, 0);
        // Verify every scene places Hero Trogdor visibly on screen with active fire at capture time!
        for kind in CelebrationKind::ALL {
            let dur = kind.duration(false).as_secs_f32();
            let t = kind.default_capture_time_secs();
            let pose = scene_pose(kind, t, dur, 1280.0, 800.0);
            assert!(
                pose.hero_alpha > 0.9,
                "{:?}: hero_alpha {:.2} must be clearly visible at capture t={t}",
                kind,
                pose.hero_alpha
            );
            assert!(
                pose.jet_power >= 0.75,
                "{:?}: jet_power {:.2} must be roaring at capture t={t}",
                kind,
                pose.jet_power
            );
            assert!(
                (0.08..=0.92).contains(&pose.hero_cx_uv)
                    && (0.15..=0.85).contains(&pose.hero_cy_uv),
                "{:?}: hero center ({:.2}, {:.2}) out of viewport bounds",
                kind,
                pose.hero_cx_uv,
                pose.hero_cy_uv
            );
        }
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

        assert!(st.is_animating());
        st.on_motion_changed(false);
        assert!(st.is_active());
        assert!(!st.is_animating());
        assert_eq!(
            st.active().unwrap().mode,
            CelebrationMode::StaticReducedMotion
        );

        st.on_focus_changed(true, t0 + Duration::from_secs(20));
        assert!(!st.is_active());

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

    #[test]
    fn pre_forge_reborn_cinder_tokens_pass_wcag_aa_contrast_across_all_five_themes() {
        for theme in DesktopTheme::ALL {
            let pal = palette(theme);
            let ink_ratio = super::super::appearance::contrast(pal.cinder_ink, pal.cinder_bg);
            assert!(
                ink_ratio >= 4.5,
                "{theme}: pre-forge Reborn cinder_ink contrast {ink_ratio:.2}:1 < 4.5:1 WCAG AA"
            );
            let ash_ratio = super::super::appearance::contrast(pal.ash, pal.cinder_bg);
            assert!(
                ash_ratio >= 4.5,
                "{theme}: pre-forge ash contrast {ash_ratio:.2}:1 < 4.5:1 WCAG AA"
            );
            // Verify EVERY instant of Reborn pre-forge, mid-flash, and post-forge holds >= 4.5:1!
            for step in -10..=30 {
                let age = (step as f32) * 0.01;
                let (bg, _border, ink) = reborn_token_colors(pal, age);
                let ratio = super::super::appearance::contrast(ink, bg);
                assert!(
                    ratio >= 4.5,
                    "{theme} at age={age:.2}s: Reborn token contrast {ratio:.2}:1 < 4.5:1 WCAG AA"
                );
            }
        }
        // Also verify flourish_overlay builds cleanly with an extra-long wrapping detail line.
        let mut st = CelebrationState::new(Instant::now());
        let _ = st.trigger_preview(
            CelebrationKind::StreakUpgrade,
            true,
            CelebrationLevel::Full,
            Instant::now(),
        );
        if let Some(active) = st.active() {
            let mut wide = active.clone();
            wide.payload.detail =
                "Sustained 30-day unbroken burn streak across 20 isolated accounts with zero stalled sessions or clipped toast dismiss controls.".into();
            let pal = palette(DesktopTheme::Paper);
            let _: Element<'_, ()> = flourish_overlay(
                &wide,
                1.2,
                3.2,
                DesktopTheme::Paper,
                pal,
                pal.gold_accent,
                (),
            );
        }
    }
}
