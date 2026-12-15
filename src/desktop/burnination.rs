//! 1M+ tok/min Trogdor Burnination celebration splash/flourish:
//! pure clock-injected trigger state machine, 3D volumetric WGSL flamethrower +
//! GPU-textured high-res hero Trogdor with dynamic firelight rim lighting,
//! 22-token charring swarm widget, and editorial HUD overlay.
use super::appearance::{Colors, primary, secondary};
use super::fluid::{
    CaptureStick, FluidSim, SimConfig, StepInput, StickInput, StickTracker, capture_stick_input,
    cursor_to_sim_uv,
};
use super::{Message, icon};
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
use trogdor::model::DesktopTheme;

pub const TRIGGER_TPM: f64 = 1_000_000.0;
pub const REARM_TPM: f64 = 750_000.0;
pub const COOLDOWN: Duration = Duration::from_secs(900);
pub const STARTUP_SETTLE: Duration = Duration::from_secs(3);
pub const ANIMATED_DURATION: Duration = Duration::from_millis(5_600);
pub const STATIC_DURATION: Duration = Duration::from_millis(4_000);
pub const DEFAULT_CAPTURE_TIME_SECS: f32 = 2.15;

// Verified programmatically against assets/brand/options/02-burninator-ink/trogdor-splash-rgba.png (601x768).
const HERO_ASPECT: f32 = 601.0 / 768.0;
const SNOUT_ANCHOR_UV: (f32, f32) = (0.1326, 0.3714);
const BODY_PIVOT_UV: (f32, f32) = (0.48, 0.56);

const TAGLINES: [&str; 6] = [
    "Burninating the tokens. Burninating the context windows.",
    "Consummate V's. Consummate throughput.",
    "Thatched-roof token cottages never stood a chance.",
    "And the Trogdor comes in the night... at over a million a minute.",
    "Beefy arm engaged. Context window officially crisped.",
    "Checkin' the rate limits... yep, everything's on fire.",
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    Animated,
    StaticReducedMotion,
    CaptureFrozen(f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeadlineCmd {
    pub generation: u64,
    pub duration: Duration,
}

#[derive(Debug, Clone, Copy)]
pub struct TriggerCtx {
    pub enabled: bool,
    pub motion: bool,
    pub focused: bool,
    pub setup_open: bool,
    pub demo: bool,
    pub capture: bool,
    pub initial_polls_pending: bool,
}

#[derive(Debug, Clone)]
pub struct ActiveSplash {
    pub generation: u64,
    pub started_at: Instant,
    pub ends_at: Instant,
    pub peak_burn: f64,
    pub peak_label: String,
    pub tagline_idx: usize,
    pub mode: Mode,
    pub is_preview: bool,
}

#[derive(Debug, Clone)]
enum StoredPhase {
    Unprimed {
        settle_until: Instant,
        seen_high: bool,
    },
    Armed {
        cooldown_until: Option<Instant>,
    },
    Latched {
        cooldown_until: Option<Instant>,
    },
}

#[derive(Debug, Clone)]
enum Phase {
    Unprimed {
        settle_until: Instant,
        seen_high: bool,
    },
    Armed {
        cooldown_until: Option<Instant>,
    },
    Latched {
        cooldown_until: Option<Instant>,
    },
    Active {
        splash: ActiveSplash,
        restore: StoredPhase,
    },
}

#[derive(Debug, Clone)]
pub struct Burnination {
    phase: Phase,
    next_generation: u64,
    tagline_counter: usize,
}

pub fn format_burn_badge(tpm: f64, is_preview: bool) -> String {
    let clean = if tpm.is_finite() && tpm > 0.0 {
        tpm
    } else {
        1_420_000.0
    };
    let rate = if clean >= 1_000_000_000_000.0 {
        ">999B tok/min".to_string()
    } else if clean >= 1_000_000_000.0 {
        format!("{:.1}B tok/min", clean / 1_000_000_000.0)
    } else if clean >= 1_000_000.0 {
        format!("{:.2}M tok/min", clean / 1_000_000.0)
    } else {
        format!("{:.0}k tok/min", clean / 1_000.0)
    };
    if is_preview {
        format!("{rate} · Preview")
    } else {
        rate
    }
}

impl Burnination {
    pub fn new(now: Instant) -> Self {
        Self {
            phase: Phase::Unprimed {
                settle_until: now + STARTUP_SETTLE,
                seen_high: false,
            },
            next_generation: 1,
            tagline_counter: 0,
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self.phase, Phase::Active { .. })
    }

    pub fn is_animating(&self) -> bool {
        matches!(
            &self.phase,
            Phase::Active {
                splash: ActiveSplash {
                    mode: Mode::Animated,
                    ..
                },
                ..
            }
        )
    }

    pub fn active(&self) -> Option<&ActiveSplash> {
        match &self.phase {
            Phase::Active { splash, .. } => Some(splash),
            _ => None,
        }
    }

    pub fn elapsed_secs(&self, now: Instant) -> f32 {
        match &self.phase {
            Phase::Active { splash, .. } => match splash.mode {
                Mode::CaptureFrozen(secs) => secs.clamp(0.0, ANIMATED_DURATION.as_secs_f32()),
                Mode::Animated | Mode::StaticReducedMotion => now
                    .saturating_duration_since(splash.started_at)
                    .as_secs_f32()
                    .clamp(0.0, ANIMATED_DURATION.as_secs_f32()),
            },
            _ => 0.0,
        }
    }

    /// Evaluate a fresh finite burn reading (`None` means stale/missing/invalid and is a strict NO-OP).
    pub fn on_observation(
        &mut self,
        burn: Option<f64>,
        ctx: TriggerCtx,
        now: Instant,
    ) -> Option<DeadlineCmd> {
        let value = burn.filter(|v| v.is_finite() && *v >= 0.0)?;

        match &mut self.phase {
            Phase::Unprimed {
                settle_until,
                seen_high,
            } => {
                if value >= TRIGGER_TPM {
                    *seen_high = true;
                }
                if now >= *settle_until && !ctx.initial_polls_pending {
                    let high = *seen_high || value >= TRIGGER_TPM;
                    self.phase = if high {
                        Phase::Latched {
                            cooldown_until: None,
                        }
                    } else {
                        Phase::Armed {
                            cooldown_until: None,
                        }
                    };
                }
                None
            }
            Phase::Latched { cooldown_until } => {
                if value < REARM_TPM {
                    let cd = *cooldown_until;
                    self.phase = Phase::Armed { cooldown_until: cd };
                }
                None
            }
            Phase::Armed { cooldown_until } => {
                if value < TRIGGER_TPM {
                    return None;
                }
                let cd = *cooldown_until;
                let cooling = cd.is_some_and(|t| now < t);
                if !ctx.enabled
                    || ctx.demo
                    || ctx.capture
                    || ctx.setup_open
                    || !ctx.focused
                    || cooling
                {
                    self.phase = Phase::Latched { cooldown_until: cd };
                    return None;
                }
                let mode = if ctx.motion {
                    Mode::Animated
                } else {
                    Mode::StaticReducedMotion
                };
                let duration = match mode {
                    Mode::Animated => ANIMATED_DURATION,
                    Mode::StaticReducedMotion => STATIC_DURATION,
                    Mode::CaptureFrozen(_) => ANIMATED_DURATION,
                };
                let generation = self.alloc_gen();
                let tagline_idx = self.next_tagline();
                let splash = ActiveSplash {
                    generation,
                    started_at: now,
                    ends_at: now + duration,
                    peak_burn: value,
                    peak_label: format_burn_badge(value, false),
                    tagline_idx,
                    mode,
                    is_preview: false,
                };
                self.phase = Phase::Active {
                    splash,
                    restore: StoredPhase::Latched {
                        cooldown_until: Some(now + COOLDOWN),
                    },
                };
                Some(DeadlineCmd {
                    generation,
                    duration,
                })
            }
            Phase::Active { splash, .. } => {
                if !splash.is_preview && value > splash.peak_burn {
                    splash.peak_burn = value;
                    splash.peak_label = format_burn_badge(value, false);
                }
                None
            }
        }
    }

    /// On-demand Settings preview: bypasses hysteresis/cooldown and restores the prior phase on exit.
    pub fn trigger_preview(
        &mut self,
        live_burn: Option<f64>,
        motion: bool,
        now: Instant,
    ) -> DeadlineCmd {
        let restore = self.snapshot_restore_phase();
        let display_burn = live_burn
            .filter(|v| v.is_finite() && *v >= TRIGGER_TPM)
            .unwrap_or(1_420_000.0);
        let mode = if motion {
            Mode::Animated
        } else {
            Mode::StaticReducedMotion
        };
        let duration = match mode {
            Mode::Animated => ANIMATED_DURATION,
            Mode::StaticReducedMotion => STATIC_DURATION,
            Mode::CaptureFrozen(_) => ANIMATED_DURATION,
        };
        let generation = self.alloc_gen();
        let tagline_idx = self.next_tagline();
        let splash = ActiveSplash {
            generation,
            started_at: now,
            ends_at: now + duration,
            peak_burn: display_burn,
            peak_label: format_burn_badge(display_burn, true),
            tagline_idx,
            mode,
            is_preview: true,
        };
        self.phase = Phase::Active { splash, restore };
        DeadlineCmd {
            generation,
            duration,
        }
    }

    /// Deterministic frozen frame for `--capture-view burnination` / `--capture-splash`.
    pub fn start_capture_frozen(&mut self, secs: f32, burn: f64, now: Instant) {
        let clamped = if secs.is_finite() {
            secs.clamp(0.0, ANIMATED_DURATION.as_secs_f32())
        } else {
            DEFAULT_CAPTURE_TIME_SECS
        };
        let display_burn = if burn.is_finite() && burn >= TRIGGER_TPM {
            burn
        } else {
            1_420_000.0
        };
        let generation = self.alloc_gen();
        let restore = self.snapshot_restore_phase();
        self.phase = Phase::Active {
            splash: ActiveSplash {
                generation,
                started_at: now,
                ends_at: now + ANIMATED_DURATION,
                peak_burn: display_burn,
                peak_label: format_burn_badge(display_burn, false),
                tagline_idx: 0,
                mode: Mode::CaptureFrozen(clamped),
                is_preview: false,
            },
            restore,
        };
    }

    pub fn on_frame(&mut self, now: Instant) -> bool {
        let expired = matches!(
            &self.phase,
            Phase::Active {
                splash: ActiveSplash {
                    mode: Mode::Animated,
                    ends_at,
                    ..
                },
                ..
            } if now >= *ends_at
        );
        if expired {
            self.finish(now);
            return true;
        }
        false
    }

    pub fn on_expired(&mut self, generation: u64, now: Instant) -> bool {
        let matches_gen = matches!(
            &self.phase,
            Phase::Active { splash, .. }
                if splash.generation == generation
                    && !matches!(splash.mode, Mode::CaptureFrozen(_))
        );
        if matches_gen {
            self.finish(now);
            return true;
        }
        false
    }

    pub fn dismiss(&mut self, now: Instant) -> bool {
        if self.is_active() {
            self.finish(now);
            true
        } else {
            false
        }
    }

    pub fn on_motion_changed(&mut self, motion: bool) {
        if !motion
            && let Phase::Active { splash, .. } = &mut self.phase
            && splash.mode == Mode::Animated
        {
            splash.mode = Mode::StaticReducedMotion;
        }
    }

    pub fn on_focus_changed(&mut self, focused: bool, now: Instant) {
        if focused
            && let Phase::Active { splash, .. } = &self.phase
            && !matches!(splash.mode, Mode::CaptureFrozen(_))
            && now >= splash.ends_at
        {
            self.finish(now);
        }
    }

    fn finish(&mut self, now: Instant) {
        let current = std::mem::replace(
            &mut self.phase,
            Phase::Latched {
                cooldown_until: None,
            },
        );
        self.phase = match current {
            Phase::Active { splash, restore } => {
                if splash.is_preview {
                    match restore {
                        StoredPhase::Unprimed {
                            settle_until,
                            seen_high,
                        } => Phase::Unprimed {
                            settle_until,
                            seen_high,
                        },
                        StoredPhase::Armed { cooldown_until } => Phase::Armed { cooldown_until },
                        StoredPhase::Latched { cooldown_until } => {
                            Phase::Latched { cooldown_until }
                        }
                    }
                } else {
                    Phase::Latched {
                        cooldown_until: Some(now + COOLDOWN),
                    }
                }
            }
            other => other,
        };
    }

    fn snapshot_restore_phase(&self) -> StoredPhase {
        match &self.phase {
            Phase::Unprimed {
                settle_until,
                seen_high,
            } => StoredPhase::Unprimed {
                settle_until: *settle_until,
                seen_high: *seen_high,
            },
            Phase::Armed { cooldown_until } => StoredPhase::Armed {
                cooldown_until: *cooldown_until,
            },
            Phase::Latched { cooldown_until } => StoredPhase::Latched {
                cooldown_until: *cooldown_until,
            },
            Phase::Active { restore, .. } => restore.clone(),
        }
    }

    fn alloc_gen(&mut self) -> u64 {
        let g = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        g
    }

    fn next_tagline(&mut self) -> usize {
        let idx = self.tagline_counter % TAGLINES.len();
        self.tagline_counter = self.tagline_counter.wrapping_add(1);
        idx
    }
}

// ============================================================================
// Choreography Math (shared identically by Shader & Token Swarm)
// ============================================================================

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
fn ease_in_back(t: f32) -> f32 {
    let u = clamp01(t);
    let c1 = 1.65;
    let c3 = c1 + 1.0;
    c3 * u * u * u - c1 * u * u
}

#[derive(Debug, Clone, Copy)]
struct Choreography {
    veil_alpha: f32,
    hero_cx_uv: f32,
    hero_cy_uv: f32,
    hero_w_h: f32, // sprite width in units of viewport height
    hero_h_h: f32, // sprite height in units of viewport height
    rot_rad: f32,
    scale_x: f32,
    scale_y: f32,
    hero_alpha: f32,
    snout_uv: (f32, f32),
    aim_rad: f32,
    jet_reach: f32,
    jet_power: f32,
    shockwave: f32,
    ember_alpha: f32,
    flex_accent: f32,
}

fn aim_angle_rad(t: f32) -> f32 {
    let deg = if t < 0.55 {
        -6.0
    } else if t < 1.25 {
        let p = smoothstep(0.55, 1.25, t);
        -6.0 + 21.0 * p
    } else if t < 2.75 {
        let p = smoothstep(1.25, 2.75, t);
        15.0 - 35.0 * p
    } else if t < 3.65 {
        let p = smoothstep(2.75, 3.65, t);
        -20.0 + 24.0 * p
    } else {
        let p = smoothstep(3.65, 4.35, t);
        4.0 - 6.0 * p
    };
    deg.to_radians()
}

fn jet_reach_at(t: f32) -> f32 {
    if !(0.55..=4.40).contains(&t) {
        0.0
    } else if t < 0.92 {
        ease_out_cubic((t - 0.55) / 0.37) * 1.06
    } else if t < 3.65 {
        1.06 + (t * 17.0).sin() * 0.03
    } else {
        (1.0 - smoothstep(3.65, 4.38, t)) * 1.06
    }
}

fn jet_power_at(t: f32) -> f32 {
    if !(0.42..=4.42).contains(&t) {
        0.0
    } else if t < 0.55 {
        smoothstep(0.42, 0.55, t) * 0.35
    } else if t < 0.72 {
        0.35 + 0.65 * ease_out_cubic((t - 0.55) / 0.17)
    } else if t < 3.65 {
        1.0 + (t * 23.0).sin() * 0.06
    } else {
        1.0 - smoothstep(3.65, 4.40, t)
    }
}

fn choreography(t: f32, w: f32, h: f32) -> Choreography {
    let w = w.max(1.0);
    let h = h.max(1.0);
    let pad_x = (w * 0.032).clamp(24.0, 48.0);
    let sprite_h = (h * 0.72).clamp(390.0, 660.0);
    let sprite_w = sprite_h * HERO_ASPECT;
    let cx_rest = w - pad_x - sprite_w * 0.44;
    let cy_rest = h * 0.52;

    let veil_in = ease_out_cubic(t / 0.24);
    let veil_out = 1.0 - smoothstep(4.95, 5.58, t);
    let veil_alpha = (veil_in * veil_out).clamp(0.0, 1.0);

    let mut dx = 0.0f32;
    let mut dy = 0.0f32;
    let mut rot_deg = 0.0f32;
    let mut sx = 1.0f32;
    let mut sy = 1.0f32;
    let mut hero_alpha = 1.0f32;
    let mut flex_accent = 0.0f32;

    if t < 0.44 {
        let p = clamp01((t - 0.05) / 0.39);
        let e = ease_out_back(p);
        dx = (1.0 - e) * (sprite_w * 1.15);
        sx = 1.0 + (1.0 - p) * 0.08;
        sy = 1.0 - (1.0 - p) * 0.04;
        rot_deg = (1.0 - e) * -7.0;
        hero_alpha = smoothstep(0.04, 0.16, t);
    } else if t < 0.55 {
        let p = smoothstep(0.44, 0.55, t);
        dx = 15.0 * p;
        dy = -4.0 * p;
        rot_deg = 5.5 * p;
        sx = 1.0 + 0.03 * p;
        sy = 1.0 + 0.03 * p;
    } else if t < 4.35 {
        let snap = smoothstep(0.55, 0.68, t);
        let blast = smoothstep(0.55, 0.70, t) * (1.0 - smoothstep(3.60, 4.30, t));
        let shake_x = ((t * 47.0).sin() * 2.2 + (t * 73.0).sin() * 1.2) * blast;
        let shake_y = (t * 53.0).cos() * 1.8 * blast;
        let shake_r = (t * 37.0).sin() * 1.3 * blast;
        dx = 15.0 * (1.0 - snap) + 8.0 * blast + shake_x;
        dy = -4.0 * (1.0 - snap) + shake_y;
        rot_deg = 5.5 * (1.0 - snap) - 2.6 * blast + shake_r;
        sx = 1.0 + 0.025 * blast;
        sy = 1.0 - 0.015 * blast;
    } else if t < 4.82 {
        let p = (t - 4.35) / 0.47;
        if p < 0.20 {
            let q = smoothstep(0.0, 0.20, p);
            dy = 6.0 * q;
            sx = 1.0 + 0.04 * q;
            sy = 1.0 - 0.04 * q;
        } else if p < 0.58 {
            let q = smoothstep(0.20, 0.58, p);
            dy = 6.0 - 16.0 * q;
            sx = 1.04 + 0.04 * q;
            sy = 0.96 + 0.09 * q;
            rot_deg = 3.8 * q;
        } else {
            let q = smoothstep(0.58, 1.0, p);
            dy = -10.0 * (1.0 - q);
            sx = 1.08 - 0.08 * q;
            sy = 1.05 - 0.05 * q;
            rot_deg = 3.8 * (1.0 - q);
        }
        flex_accent = smoothstep(4.52, 4.60, t) * (1.0 - smoothstep(4.68, 4.78, t));
    } else {
        let p = clamp01((t - 4.82) / 0.65);
        let e = ease_in_back(p);
        dx = e * (sprite_w * 1.25);
        rot_deg = e * 6.0;
        hero_alpha = 1.0 - smoothstep(5.15, 5.48, t);
    }

    let hero_x = cx_rest + dx;
    let hero_y = cy_rest + dy;
    let rot_rad = rot_deg.to_radians();

    let local_x = (SNOUT_ANCHOR_UV.0 - BODY_PIVOT_UV.0) * sprite_w * sx;
    let local_y = (SNOUT_ANCHOR_UV.1 - BODY_PIVOT_UV.1) * sprite_h * sy;
    let cr = rot_rad.cos();
    let sr = rot_rad.sin();
    let snout_x = hero_x + local_x * cr - local_y * sr;
    let snout_y = hero_y + local_x * sr + local_y * cr;

    let shockwave = if (0.55..=0.95).contains(&t) {
        (t - 0.55) / 0.40
    } else {
        0.0
    };
    let ember_alpha = smoothstep(0.68, 1.05, t) * (1.0 - smoothstep(4.65, 5.45, t));

    Choreography {
        veil_alpha,
        hero_cx_uv: hero_x / w,
        hero_cy_uv: hero_y / h,
        hero_w_h: sprite_w / h,
        hero_h_h: sprite_h / h,
        rot_rad,
        scale_x: sx,
        scale_y: sy,
        hero_alpha,
        snout_uv: (snout_x / w, snout_y / h),
        aim_rad: aim_angle_rad(t),
        jet_reach: jet_reach_at(t),
        jet_power: jet_power_at(t),
        shockwave,
        ember_alpha,
        flex_accent,
    }
}

// ============================================================================
// Z=2+3: Real 2D GPU Navier-Stokes Flamethrower + GPU-Textured Hero Trogdor
// ============================================================================

const SPLASH_FIXED_DT: f32 = 1.0 / 60.0;
const SPLASH_MAX_WARMUP_STEPS: u32 = 84;

#[derive(Debug, Clone, Copy)]
struct BurninationShader {
    time: f32,
    theme: DesktopTheme,
    generation: u64,
    frozen: bool,
    cursor_uv: Option<(f32, f32, f32)>,
    capture_stick: Option<CaptureStick>,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SplashUniform {
    time: f32,
    width: f32,
    height: f32,
    theme_mode: f32,
    snout_x: f32,
    snout_y: f32,
    aim_rad: f32,
    jet_reach: f32,
    jet_power: f32,
    shockwave: f32,
    ember_alpha: f32,
    is_srgb: f32,
    hero_cx: f32,
    hero_cy: f32,
    hero_w: f32,
    hero_h: f32,
    hero_rot: f32,
    hero_sx: f32,
    hero_sy: f32,
    hero_alpha: f32,
    flex_accent: f32,
    _pad1: f32,
    _pad2: f32,
    _pad3: f32,
}

fn theme_mode(theme: DesktopTheme) -> f32 {
    match theme {
        DesktopTheme::Graphite => 0.0,
        DesktopTheme::Midnight => 1.0,
        DesktopTheme::Paper => 2.0,
        DesktopTheme::DreSynth => 3.0,
        DesktopTheme::Pedurple => 4.0,
    }
}

fn splash_step_input(t: f32, width: f32, height: f32, stick: StickInput) -> StepInput {
    let ch = choreography(t, width, height);
    let dir_x = -ch.aim_rad.cos();
    // Screen +y is DOWN while fluid sim +y is UP: negate sin(aim_rad)!
    let dir_y = -ch.aim_rad.sin();
    let jet_speed = 365.0 * (0.45 + 0.55 * ch.jet_reach);
    StepInput {
        dt: SPLASH_FIXED_DT,
        time: t,
        intensity: ch.jet_power,
        emitter_x: ch.snout_uv.0,
        emitter_y: 1.0 - ch.snout_uv.1,
        dir_x,
        dir_y,
        jet_speed,
        jet_radius: 0.025,
        shockwave: ch.shockwave,
        stick,
        wind: super::fluid::Wind3D::CALM,
    }
}

impl<M> shader::Program<M> for BurninationShader {
    type State = ();
    type Primitive = Self;
    fn draw(&self, _: &(), cursor: mouse::Cursor, bounds: Rectangle) -> Self {
        let mut out = *self;
        if !self.frozen
            && let Some(pos) = cursor.position_in(bounds)
            && let Some((u, v, w)) =
                cursor_to_sim_uv(pos.x, pos.y, bounds.width, bounds.height, true)
        {
            // Keep HUD lockup (top-left) and Dismiss/Disable dock (bottom-right) calm on hover.
            let over_hud = (u < 0.34 && v > 0.84) || (u > 0.70 && v < 0.16);
            if !over_hud {
                out.cursor_uv = Some((u, v, w));
            }
        }
        out
    }
}

struct ShaderPipeline {
    sim: FluidSim,
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    binds: [wgpu::BindGroup; 2],
    is_srgb: bool,
    draw_active: bool,
    last_gen: Option<u64>,
    last_time: Option<f32>,
    sim_accum: f32,
    frozen_latch: Option<(u64, u32, Option<CaptureStick>)>,
    stick: StickTracker,
}

impl shader::Pipeline for ShaderPipeline {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let mut sim = FluidSim::new(
            device,
            SimConfig::FLAMETHROWER,
            "Trogdor Burnination FluidSim",
        );
        sim.clear(device, queue);

        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Trogdor Burnination Flamethrower + Hero"),
            source: wgpu::ShaderSource::Wgsl(include_str!("burnination.wgsl").into()),
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Burnination Uniform"),
            size: std::mem::size_of::<SplashUniform>() as u64,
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
            label: Some("Trogdor Hero Sprite"),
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
            label: Some("Trogdor Hero Sampler"),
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
            label: Some("Trogdor Burnination Fluid Jet + Hero"),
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
            last_time: None,
            sim_accum: 0.0,
            frozen_latch: None,
            stick: StickTracker::default(),
        }
    }
}

impl shader::Primitive for BurninationShader {
    type Pipeline = ShaderPipeline;
    fn prepare(
        &self,
        pipeline: &mut ShaderPipeline,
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
            pipeline.stick.reset();
            return;
        }

        // Reset fluid grid cleanly whenever a new splash generation starts (INV-FIRE-06).
        if pipeline.last_gen != Some(self.generation) {
            pipeline.sim.clear(device, queue);
            pipeline.stick.reset();
            pipeline.last_gen = Some(self.generation);
            pipeline.last_time = None;
            pipeline.sim_accum = 0.0;
            pipeline.frozen_latch = None;
        }

        if self.frozen {
            // Deterministic headless-capture pre-warm stepping real sweeping choreography!
            pipeline.stick.reset();
            let key = (self.generation, self.time.to_bits(), self.capture_stick);
            if pipeline.frozen_latch != Some(key) {
                pipeline.sim.clear(device, queue);
                let start_t = (self.time - 1.35).max(0.45);
                if self.time > start_t {
                    let steps = (((self.time - start_t) / SPLASH_FIXED_DT).ceil() as u32)
                        .clamp(1, SPLASH_MAX_WARMUP_STEPS);
                    let dt_span = (self.time - start_t) / steps as f32;
                    for k in 0..steps {
                        let st = start_t + (k as f32 + 1.0) * dt_span;
                        let stick = self
                            .capture_stick
                            .map(|mode| {
                                capture_stick_input(
                                    mode,
                                    true,
                                    k,
                                    steps,
                                    SPLASH_FIXED_DT,
                                    pipeline.sim.config,
                                )
                            })
                            .unwrap_or_default();
                        pipeline.sim.step(
                            device,
                            queue,
                            splash_step_input(st, bounds.width, bounds.height, stick),
                        );
                    }
                }
                pipeline.frozen_latch = Some(key);
                pipeline.last_time = Some(self.time);
                pipeline.sim_accum = 0.0;
            }
        } else {
            pipeline.frozen_latch = None;
            let bounds_px = (
                bounds.width.clamp(0.0, 16384.0).round() as u32,
                bounds.height.clamp(0.0, 16384.0).round() as u32,
            );
            pipeline.stick.sync_surface(self.generation, bounds_px);
            if self.cursor_uv.is_none() {
                pipeline.stick.reset();
            }
            if let Some(prev) = pipeline.last_time {
                let raw_dt = (self.time - prev).max(0.0);
                pipeline.last_time = Some(self.time);
                let (steps, rem) = super::flame::advance_fixed_timestep(
                    pipeline.sim_accum,
                    raw_dt,
                    SPLASH_FIXED_DT,
                    2,
                );
                pipeline.sim_accum = rem;
                if steps > 0 {
                    let step_span = (steps as f32) * SPLASH_FIXED_DT;
                    let base_t = (self.time - rem - step_span).max(0.0);
                    let seg = pipeline.stick.begin_frame(self.cursor_uv, step_span);
                    for k in 0..steps {
                        let st = base_t + (k as f32 + 1.0) * SPLASH_FIXED_DT;
                        let stick = StickTracker::substep_input(
                            seg,
                            k,
                            steps,
                            SPLASH_FIXED_DT,
                            pipeline.sim.config,
                            0.048,
                        );
                        pipeline.sim.step(
                            device,
                            queue,
                            splash_step_input(st, bounds.width, bounds.height, stick),
                        );
                    }
                    pipeline.stick.commit(self.cursor_uv);
                }
            } else {
                let seg = pipeline.stick.begin_frame(self.cursor_uv, SPLASH_FIXED_DT);
                let stick = StickTracker::substep_input(
                    seg,
                    0,
                    1,
                    SPLASH_FIXED_DT,
                    pipeline.sim.config,
                    0.048,
                );
                pipeline.sim.step(
                    device,
                    queue,
                    splash_step_input(self.time, bounds.width, bounds.height, stick),
                );
                pipeline.stick.commit(self.cursor_uv);
                pipeline.last_time = Some(self.time);
                pipeline.sim_accum = 0.0;
            }
        }

        let ch = choreography(self.time, bounds.width, bounds.height);
        let scale = if viewport.scale_factor().is_finite() && viewport.scale_factor() > 0.0 {
            viewport.scale_factor().clamp(0.5, 8.0)
        } else {
            1.0
        };
        let u = SplashUniform {
            time: self.time,
            width: (bounds.width * scale).clamp(1.0, 16384.0),
            height: (bounds.height * scale).clamp(1.0, 16384.0),
            theme_mode: theme_mode(self.theme),
            snout_x: ch.snout_uv.0,
            snout_y: ch.snout_uv.1,
            aim_rad: ch.aim_rad,
            jet_reach: ch.jet_reach,
            jet_power: ch.jet_power,
            shockwave: ch.shockwave,
            ember_alpha: ch.ember_alpha,
            is_srgb: if pipeline.is_srgb { 1.0 } else { 0.0 },
            hero_cx: ch.hero_cx_uv,
            hero_cy: ch.hero_cy_uv,
            hero_w: ch.hero_w_h,
            hero_h: ch.hero_h_h,
            hero_rot: ch.rot_rad,
            hero_sx: ch.scale_x,
            hero_sy: ch.scale_y,
            hero_alpha: ch.hero_alpha,
            flex_accent: ch.flex_accent,
            _pad1: 0.0,
            _pad2: 0.0,
            _pad3: 0.0,
        };
        queue.write_buffer(&pipeline.uniform, 0, bytemuck::bytes_of(&u));
    }

    fn draw(&self, pipeline: &ShaderPipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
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
// Z=1: Native Iced Widget for Backdrop Veil + 22 Floating/Charring LLM Tokens
// ============================================================================

struct TokenSpec {
    label: &'static str,
    nx: f32,
    ny: f32,
    depth: u8,
    t_hit: f32,
    phase: f32,
    callout: Option<&'static str>,
}

const TOKENS: [TokenSpec; 22] = [
    TokenSpec {
        label: "KV",
        nx: 0.54,
        ny: 0.50,
        depth: 2,
        t_hit: 0.78,
        phase: 0.4,
        callout: Some("!"),
    },
    TokenSpec {
        label: "V's",
        nx: 0.50,
        ny: 0.64,
        depth: 1,
        t_hit: 0.92,
        phase: 1.7,
        callout: None,
    },
    TokenSpec {
        label: "0xFF",
        nx: 0.44,
        ny: 0.73,
        depth: 0,
        t_hit: 1.04,
        phase: 2.9,
        callout: None,
    },
    TokenSpec {
        label: "fn",
        nx: 0.35,
        ny: 0.77,
        depth: 1,
        t_hit: 1.16,
        phase: 4.1,
        callout: None,
    },
    TokenSpec {
        label: "4096",
        nx: 0.24,
        ny: 0.75,
        depth: 2,
        t_hit: 1.24,
        phase: 5.3,
        callout: None,
    },
    TokenSpec {
        label: "burn()",
        nx: 0.13,
        ny: 0.72,
        depth: 1,
        t_hit: 1.32,
        phase: 0.9,
        callout: None,
    },
    TokenSpec {
        label: "token",
        nx: 0.47,
        ny: 0.56,
        depth: 1,
        t_hit: 1.44,
        phase: 2.1,
        callout: None,
    },
    TokenSpec {
        label: "JSON",
        nx: 0.38,
        ny: 0.61,
        depth: 2,
        t_hit: 1.56,
        phase: 3.4,
        callout: Some("AAAH!"),
    },
    TokenSpec {
        label: "async",
        nx: 0.28,
        ny: 0.63,
        depth: 1,
        t_hit: 1.68,
        phase: 4.8,
        callout: None,
    },
    TokenSpec {
        label: "cache",
        nx: 0.18,
        ny: 0.61,
        depth: 0,
        t_hit: 1.80,
        phase: 1.2,
        callout: None,
    },
    TokenSpec {
        label: "logit",
        nx: 0.09,
        ny: 0.56,
        depth: 1,
        t_hit: 1.92,
        phase: 2.6,
        callout: None,
    },
    TokenSpec {
        label: "attn",
        nx: 0.49,
        ny: 0.42,
        depth: 0,
        t_hit: 2.00,
        phase: 3.9,
        callout: None,
    },
    TokenSpec {
        label: "prompt",
        nx: 0.39,
        ny: 0.48,
        depth: 2,
        t_hit: 2.12,
        phase: 5.1,
        callout: None,
    },
    TokenSpec {
        label: "stream",
        nx: 0.29,
        ny: 0.50,
        depth: 1,
        t_hit: 2.24,
        phase: 0.7,
        callout: None,
    },
    TokenSpec {
        label: "vec!",
        nx: 0.19,
        ny: 0.46,
        depth: 2,
        t_hit: 2.36,
        phase: 1.9,
        callout: None,
    },
    TokenSpec {
        label: "tool_use",
        nx: 0.09,
        ny: 0.43,
        depth: 0,
        t_hit: 2.48,
        phase: 3.2,
        callout: None,
    },
    TokenSpec {
        label: "think",
        nx: 0.45,
        ny: 0.31,
        depth: 1,
        t_hit: 2.62,
        phase: 4.4,
        callout: None,
    },
    TokenSpec {
        label: "softmax",
        nx: 0.34,
        ny: 0.35,
        depth: 0,
        t_hit: 2.74,
        phase: 5.6,
        callout: None,
    },
    TokenSpec {
        label: "<|im_start|>",
        nx: 0.22,
        ny: 0.33,
        depth: 1,
        t_hit: 2.88,
        phase: 1.1,
        callout: None,
    },
    TokenSpec {
        label: "context",
        nx: 0.11,
        ny: 0.30,
        depth: 2,
        t_hit: 3.02,
        phase: 2.4,
        callout: Some("OH NO!"),
    },
    TokenSpec {
        label: "128k",
        nx: 0.36,
        ny: 0.25,
        depth: 1,
        t_hit: 3.16,
        phase: 3.7,
        callout: None,
    },
    TokenSpec {
        label: "<|eot|>",
        nx: 0.25,
        ny: 0.24,
        depth: 0,
        t_hit: 3.28,
        phase: 4.9,
        callout: None,
    },
];

struct ThemePalette {
    veil: Color,
    pill_bg: Color,
    pill_border: Color,
    pill_text: Color,
    flash_bg: Color,
    flash_border: Color,
    cinder_bg: Color,
    crack_hot: Color,
    crack_mid: Color,
    ash: Color,
    spark: Color,
    callout_bg: Color,
    callout_text: Color,
}

fn palette(theme: DesktopTheme) -> ThemePalette {
    match theme {
        DesktopTheme::Graphite => ThemePalette {
            veil: Color::from_rgba8(11, 14, 19, 0.72),
            pill_bg: Color::from_rgb8(27, 33, 42),
            pill_border: Color::from_rgb8(57, 70, 85),
            pill_text: Color::from_rgb8(241, 244, 248),
            flash_bg: Color::from_rgb8(255, 247, 214),
            flash_border: Color::from_rgb8(255, 176, 86),
            cinder_bg: Color::from_rgb8(22, 18, 18),
            crack_hot: Color::from_rgb8(255, 209, 92),
            crack_mid: Color::from_rgb8(255, 122, 26),
            ash: Color::from_rgb8(43, 38, 38),
            spark: Color::from_rgb8(255, 184, 72),
            callout_bg: Color::from_rgb8(255, 246, 224),
            callout_text: Color::from_rgb8(20, 16, 14),
        },
        DesktopTheme::Midnight => ThemePalette {
            veil: Color::from_rgba8(8, 13, 26, 0.74),
            pill_bg: Color::from_rgb8(21, 34, 57),
            pill_border: Color::from_rgb8(62, 85, 118),
            pill_text: Color::from_rgb8(239, 244, 255),
            flash_bg: Color::from_rgb8(228, 248, 255),
            flash_border: Color::from_rgb8(99, 197, 255),
            cinder_bg: Color::from_rgb8(12, 20, 38),
            crack_hot: Color::from_rgb8(181, 240, 255),
            crack_mid: Color::from_rgb8(56, 198, 255),
            ash: Color::from_rgb8(28, 42, 69),
            spark: Color::from_rgb8(120, 222, 255),
            callout_bg: Color::from_rgb8(224, 246, 255),
            callout_text: Color::from_rgb8(10, 18, 34),
        },
        DesktopTheme::Paper => ThemePalette {
            veil: Color::from_rgba8(234, 239, 245, 0.80),
            pill_bg: Color::from_rgb8(255, 255, 255),
            pill_border: Color::from_rgb8(166, 178, 194),
            pill_text: Color::from_rgb8(23, 32, 45),
            flash_bg: Color::from_rgb8(255, 240, 212),
            flash_border: Color::from_rgb8(200, 52, 22),
            cinder_bg: Color::from_rgb8(35, 27, 28),
            crack_hot: Color::from_rgb8(255, 153, 51),
            crack_mid: Color::from_rgb8(217, 59, 24),
            ash: Color::from_rgb8(46, 37, 39),
            spark: Color::from_rgb8(217, 72, 24),
            callout_bg: Color::from_rgb8(23, 32, 45),
            callout_text: Color::from_rgb8(255, 255, 255),
        },
        DesktopTheme::DreSynth => ThemePalette {
            veil: Color::from_rgba8(13, 2, 33, 0.76),
            pill_bg: Color::from_rgb8(21, 5, 48),
            pill_border: Color::from_rgb8(0, 212, 170),
            pill_text: Color::from_rgb8(240, 230, 255),
            flash_bg: Color::from_rgb8(224, 255, 248),
            flash_border: Color::from_rgb8(0, 255, 204),
            cinder_bg: Color::from_rgb8(24, 4, 46),
            crack_hot: Color::from_rgb8(0, 255, 204),
            crack_mid: Color::from_rgb8(255, 68, 238),
            ash: Color::from_rgb8(42, 14, 72),
            spark: Color::from_rgb8(255, 68, 238),
            callout_bg: Color::from_rgb8(224, 255, 248),
            callout_text: Color::from_rgb8(13, 2, 33),
        },
        DesktopTheme::Pedurple => ThemePalette {
            veil: Color::from_rgba8(20, 20, 26, 0.76),
            pill_bg: Color::from_rgb8(43, 39, 53),
            pill_border: Color::from_rgb8(125, 104, 173),
            pill_text: Color::from_rgb8(244, 243, 247),
            flash_bg: Color::from_rgb8(242, 234, 255),
            flash_border: Color::from_rgb8(176, 124, 255),
            cinder_bg: Color::from_rgb8(30, 22, 46),
            crack_hot: Color::from_rgb8(208, 166, 255),
            crack_mid: Color::from_rgb8(145, 70, 255),
            ash: Color::from_rgb8(50, 42, 68),
            spark: Color::from_rgb8(194, 148, 255),
            callout_bg: Color::from_rgb8(242, 234, 255),
            callout_text: Color::from_rgb8(26, 20, 38),
        },
    }
}

#[inline]
fn with_alpha(c: Color, a: f32) -> Color {
    Color {
        a: (c.a * a).clamp(0.0, 1.0),
        ..c
    }
}

#[inline]
fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let u = clamp01(t);
    Color {
        r: a.r + (b.r - a.r) * u,
        g: a.g + (b.g - a.g) * u,
        b: a.b + (b.b - a.b) * u,
        a: a.a + (b.a - a.a) * u,
    }
}

struct TokenSwarmWidget {
    time: f32,
    theme: DesktopTheme,
}

impl Widget<Message, iced::Theme, iced::Renderer> for TokenSwarmWidget {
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
        let w = bounds.width.max(1.0);
        let h = bounds.height.max(1.0);
        let t = self.time;
        let pal = palette(self.theme);
        let ch = choreography(t, w, h);

        // 1. Subtle theme-calibrated backdrop veil
        if ch.veil_alpha > 0.005 {
            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    border: Border::default(),
                    shadow: Shadow::default(),
                    snap: false,
                },
                with_alpha(pal.veil, ch.veil_alpha),
            );
        }

        let clip = bounds.intersection(viewport).unwrap_or(bounds);

        // 2. Draw all 22 token pills sorted by depth (0 -> 1 -> 2)
        for depth in 0..=2u8 {
            for (idx, tok) in TOKENS.iter().enumerate() {
                if tok.depth != depth {
                    continue;
                }
                let delay = idx as f32 * 0.009;
                if t < delay {
                    continue;
                }
                let age = t - tok.t_hit;
                if age > 1.38 {
                    continue;
                }
                let enter = ease_out_back(((t - delay) / 0.24).min(1.0));
                let exit_fade = 1.0 - smoothstep(4.95, 5.45, t);
                if exit_fade <= 0.005 {
                    continue;
                }

                let depth_scale = match depth {
                    0 => 0.84,
                    1 => 1.00,
                    _ => 1.12,
                };
                let depth_alpha = match depth {
                    0 => 0.80,
                    1 => 0.96,
                    _ => 1.00,
                };
                let bob_speed = match depth {
                    0 => 1.5,
                    1 => 2.1,
                    _ => 2.6,
                };

                let base_x = bounds.x + tok.nx * w;
                let base_y = bounds.y + tok.ny * h;
                let bob_y = (t * bob_speed + tok.phase).sin() * 4.5 * depth_scale;

                let mut px = base_x;
                let mut py = base_y + bob_y;
                let mut scale = depth_scale * (0.80 + 0.20 * enter);
                let font_size = (12.5 * depth_scale).clamp(10.0, 15.0);
                let pill_w = (tok.label.len() as f32 * font_size * 0.64 + 22.0).max(46.0);
                let pill_h = 26.0 * depth_scale;

                if age < 0.0 {
                    // Stage 1 (Intact bob) -> Stage 2 (Panic jitter + comic reaction speech tag!)
                    let panic = smoothstep(-0.36, -0.02, age);
                    if panic > 0.01 {
                        px += (t * 68.0 + tok.phase * 5.0).sin() * 3.8 * panic;
                        py += (t * 59.0 + tok.phase * 3.0).cos() * 2.6 * panic - 3.5 * panic;
                    }
                    let a = depth_alpha * exit_fade * smoothstep(delay, delay + 0.12, t);
                    let border_col = lerp_color(pal.pill_border, pal.crack_mid, panic * 0.65);
                    draw_token_pill(
                        renderer,
                        Point::new(px, py),
                        Size::new(pill_w * scale, pill_h * scale),
                        with_alpha(pal.pill_bg, a),
                        with_alpha(border_col, a),
                        with_alpha(pal.pill_text, a),
                        tok.label,
                        font_size * (0.85 + 0.15 * enter),
                        depth == 2,
                        clip,
                    );

                    if let Some(tag) = tok.callout
                        && panic > 0.16
                    {
                        let pop = ease_out_back(((panic - 0.16) / 0.55).min(1.0));
                        let tag_w = tag.len() as f32 * 7.2 + 16.0;
                        let tag_h = 19.0;
                        let ty = py - (pill_h * scale) * 0.5 - 14.0 - (1.0 - pop) * 5.0;
                        let ta = a * smoothstep(0.16, 0.32, panic);
                        let tag_rect = Rectangle::new(
                            Point::new(px - tag_w * 0.5, ty - tag_h * 0.5),
                            Size::new(tag_w, tag_h),
                        );
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: tag_rect,
                                border: Border {
                                    color: with_alpha(pal.crack_mid, ta),
                                    width: 1.2,
                                    radius: 5.0.into(),
                                },
                                shadow: Shadow::default(),
                                snap: true,
                            },
                            with_alpha(pal.callout_bg, ta),
                        );
                        adv_text::Renderer::fill_text(
                            renderer,
                            RawText {
                                content: tag.to_string(),
                                bounds: tag_rect.size(),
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
                            Point::new(tag_rect.center_x(), tag_rect.center_y()),
                            with_alpha(pal.callout_text, ta),
                            clip,
                        );
                    }
                } else if age < 0.68 {
                    // Stage 3 (Incandescent Flash 0..0.16s) -> Stage 4 (Charred Cinder + Ember Glow 0.16..0.68s)
                    let impulse = age.min(0.68);
                    let dir_y = if idx.is_multiple_of(2) { -1.0 } else { 1.0 };
                    px -= impulse * (58.0 + (idx % 5) as f32 * 7.0);
                    py += impulse * dir_y * (14.0 + (idx % 3) as f32 * 6.0);

                    let (bg, border, txt_col) = if age < 0.16 {
                        let f = age / 0.16;
                        scale *= 1.15 - 0.13 * f;
                        (
                            lerp_color(pal.flash_bg, pal.cinder_bg, f * f),
                            lerp_color(pal.flash_border, pal.crack_hot, f),
                            lerp_color(pal.cinder_bg, pal.crack_hot, f),
                        )
                    } else {
                        let c = (age - 0.16) / 0.52;
                        scale *= 1.02 - 0.14 * c;
                        (
                            pal.cinder_bg,
                            lerp_color(pal.crack_hot, pal.ash, c * 0.85),
                            lerp_color(pal.crack_hot, pal.ash, 0.42 + c * 0.50),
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
                        with_alpha(txt_col, a),
                        tok.label,
                        font_size * (scale / depth_scale).clamp(0.8, 1.15),
                        false,
                        clip,
                    );

                    // Glowing molten ember fracture streaks across charred cinder
                    if age >= 0.12 {
                        let glow = (1.0 - smoothstep(0.20, 0.66, age)) * a;
                        if glow > 0.04 {
                            let crack_col = lerp_color(
                                pal.crack_hot,
                                pal.crack_mid,
                                smoothstep(0.14, 0.55, age),
                            );
                            for k in 0..3usize {
                                let kf = k as f32;
                                let cx = px - pw * 0.28 + kf * (pw * 0.26);
                                let cy = py + ((k % 2) as f32 - 0.5) * ph * 0.24;
                                renderer.fill_quad(
                                    renderer::Quad {
                                        bounds: Rectangle::new(
                                            Point::new(cx, cy - 1.0),
                                            Size::new(pw * 0.18, 2.0),
                                        ),
                                        border: Border {
                                            radius: 1.0.into(),
                                            ..Default::default()
                                        },
                                        shadow: Shadow::default(),
                                        snap: false,
                                    },
                                    with_alpha(crack_col, glow * 0.88),
                                );
                            }
                        }
                    }
                } else {
                    // Stage 5: Tumbling ash flakes & twinkling ember sparks disintegration
                    let d = age - 0.68;
                    let dir_y = if idx.is_multiple_of(2) { -1.0 } else { 1.0 };
                    let origin_x = base_x - 0.68 * (58.0 + (idx % 5) as f32 * 7.0);
                    let origin_y = base_y + bob_y + 0.68 * dir_y * (14.0 + (idx % 3) as f32 * 6.0);

                    if d < 0.24 {
                        let fa = (1.0 - d / 0.24) * depth_alpha * exit_fade;
                        let shrink = 0.88 - 0.28 * (d / 0.24);
                        draw_token_pill(
                            renderer,
                            Point::new(origin_x - d * 26.0, origin_y - d * 12.0),
                            Size::new(pill_w * scale * shrink, pill_h * scale * shrink),
                            with_alpha(pal.cinder_bg, fa),
                            with_alpha(pal.ash, fa),
                            with_alpha(pal.ash, fa),
                            tok.label,
                            font_size * shrink,
                            false,
                            clip,
                        );
                    }

                    let flake_alpha = (1.0 - smoothstep(0.18, 0.70, d)) * exit_fade;
                    if flake_alpha > 0.02 {
                        for k in 0..6usize {
                            let kf = k as f32;
                            let seed = tok.phase + kf * 2.17;
                            let vx = -26.0 - (seed.sin().abs() * 46.0);
                            let vy = -28.0 - (seed.cos().abs() * 36.0);
                            let fx =
                                origin_x + (kf - 2.5) * 6.5 + vx * d + (t * 5.2 + seed).sin() * 4.5;
                            let fy = origin_y + ((k % 3) as f32 - 1.0) * 5.0 + vy * d;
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
                                with_alpha(pal.ash, flake_alpha * 0.92),
                            );
                        }
                        for k in 0..3usize {
                            let kf = k as f32;
                            let seed = tok.phase * 1.7 + kf * 3.11;
                            let sx =
                                origin_x - d * (42.0 + kf * 18.0) + (t * 9.0 + seed).sin() * 6.0;
                            let sy = origin_y - d * (38.0 + kf * 16.0);
                            let twinkle = 0.55 + 0.45 * (t * 18.0 + seed).sin();
                            let r = 2.8 + (k % 2) as f32 * 1.1;
                            renderer.fill_quad(
                                renderer::Quad {
                                    bounds: Rectangle::new(
                                        Point::new(sx - r * 0.5, sy - r * 0.5),
                                        Size::new(r, r),
                                    ),
                                    border: Border {
                                        radius: (r * 0.5).into(),
                                        ..Default::default()
                                    },
                                    shadow: Shadow::default(),
                                    snap: false,
                                },
                                with_alpha(pal.spark, flake_alpha * twinkle),
                            );
                        }
                    }
                }
            }
        }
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
                width: 1.2,
                radius: 7.0.into(),
            },
            shadow: if elevated {
                Shadow {
                    color: Color::from_rgba8(0, 0, 0, 0.22 * bg.a),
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
            font: Font::MONOSPACE,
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
// Z=4: Shared Viewport-Bounded Overlay Wrapper (Crew + Standalone)
// ============================================================================

pub fn overlay_view<'a>(
    splash: &'a ActiveSplash,
    elapsed: f32,
    theme: DesktopTheme,
    c: Colors,
    capture_stick: Option<CaptureStick>,
) -> Element<'a, Message> {
    let tagline = TAGLINES[splash.tagline_idx % TAGLINES.len()];
    let pal = palette(theme);

    if splash.mode == Mode::StaticReducedMotion {
        let card = container(
            column![
                row![
                    iced::widget::image(icon::hero_splash())
                        .width(84)
                        .height(107),
                    column![
                        text("1M+ TOK/MIN MILESTONE")
                            .size(11)
                            .font(Font::MONOSPACE)
                            .color(c.accent),
                        row![
                            text("BURNINATED!")
                                .size(30)
                                .font(Font {
                                    weight: Weight::Black,
                                    ..Font::MONOSPACE
                                })
                                .color(c.ink),
                            rate_pill(&splash.peak_label, theme, 1.0),
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center),
                        text(tagline).size(13).color(c.muted),
                    ]
                    .spacing(6)
                    .width(Fill),
                ]
                .spacing(16)
                .align_y(Alignment::Center),
                row![
                    Space::new().width(Fill),
                    button("Disable splash")
                        .padding([10, 14])
                        .style(secondary)
                        .on_press(Message::DisableBurninationSplash),
                    button("Dismiss (Esc)")
                        .padding([10, 14])
                        .style(primary)
                        .on_press(Message::DismissBurnination),
                ]
                .spacing(8),
            ]
            .spacing(14),
        )
        .padding(20)
        .max_width(560)
        .style(move |_| container::Style {
            background: Some(c.surface.into()),
            border: Border {
                width: 1.5,
                color: c.accent,
                radius: 12.into(),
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
        .on_press(Message::DismissBurnination);

        return opaque(
            container(scrim)
                .width(Fill)
                .height(Fill)
                .id("burnination-overlay"),
        );
    }

    let t = match splash.mode {
        Mode::CaptureFrozen(s) => s,
        _ => elapsed,
    };
    let hud_alpha =
        ease_out_cubic(((t - 0.12) / 0.25).clamp(0.0, 1.0)) * (1.0 - smoothstep(4.95, 5.55, t));

    let hero_title_col = with_alpha(c.ink, hud_alpha);
    let kicker_col = with_alpha(c.accent, hud_alpha);
    let sub_col = with_alpha(c.muted, hud_alpha);

    let lockup_inner = column![
        text("1M+ TOK/MIN MILESTONE")
            .size(11)
            .font(Font {
                weight: Weight::Bold,
                ..Font::MONOSPACE
            })
            .color(kicker_col),
        row![
            text("BURNINATED!")
                .size(34)
                .font(Font {
                    weight: Weight::Black,
                    ..Font::MONOSPACE
                })
                .color(hero_title_col),
            rate_pill(&splash.peak_label, theme, hud_alpha),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
        text(tagline).size(13).color(sub_col),
    ]
    .spacing(5);

    // Solid opaque backing (faded strictly by hud_alpha) eliminates linear-space bleed-through
    // from underlying header chrome and the bright Act 2 upper flame sweep.
    let lockup_bg = match theme {
        DesktopTheme::Graphite => Color::from_rgba8(17, 21, 27, hud_alpha),
        DesktopTheme::Midnight => Color::from_rgba8(13, 21, 38, hud_alpha),
        DesktopTheme::Paper => Color::from_rgba8(255, 255, 255, hud_alpha),
        DesktopTheme::DreSynth => Color::from_rgba8(18, 4, 43, hud_alpha),
        DesktopTheme::Pedurple => Color::from_rgba8(31, 31, 38, hud_alpha),
    };
    let lockup: Element<'a, Message> = container(lockup_inner)
        .padding([12, 16])
        .style(move |_| container::Style {
            background: Some(lockup_bg.into()),
            border: Border {
                width: 1.0,
                color: with_alpha(c.line, hud_alpha),
                radius: 12.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba8(0, 0, 0, 0.34 * hud_alpha),
                offset: Vector::new(0.0, 4.0),
                blur_radius: 14.0,
            },
            ..Default::default()
        })
        .into();

    let dock_bg = match theme {
        DesktopTheme::Graphite => Color::from_rgba8(27, 33, 42, 0.98),
        DesktopTheme::Midnight => Color::from_rgba8(21, 34, 57, 0.98),
        DesktopTheme::Paper => Color::from_rgba8(255, 255, 255, 0.98),
        DesktopTheme::DreSynth => Color::from_rgba8(21, 5, 48, 0.98),
        DesktopTheme::Pedurple => Color::from_rgba8(43, 39, 53, 0.98),
    };
    let control_dock = container(
        row![
            button(text("Dismiss (Esc)").size(12))
                .padding([10, 14])
                .style(secondary)
                .on_press(Message::DismissBurnination),
            button(text("Disable splash").size(12).color(c.muted))
                .padding([10, 12])
                .style(button::text)
                .on_press(Message::DisableBurninationSplash),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding(5)
    .height(Length::Shrink)
    .style(move |_| container::Style {
        background: Some(dock_bg.into()),
        border: Border {
            width: 1.0,
            color: c.line,
            radius: 10.into(),
        },
        ..Default::default()
    });

    let hud_layer = column![
        row![lockup, Space::new().width(Fill)].align_y(Alignment::Start),
        Space::new().height(Fill),
        row![Space::new().width(Fill), control_dock].align_y(Alignment::End),
    ]
    .padding(24)
    .width(Fill)
    .height(Fill);

    let anim_stack = mouse_area(
        stack![
            Element::new(TokenSwarmWidget { time: t, theme }),
            shader(BurninationShader {
                time: t,
                theme,
                generation: splash.generation,
                frozen: matches!(splash.mode, Mode::CaptureFrozen(_)),
                cursor_uv: None,
                capture_stick,
            })
            .width(Fill)
            .height(Fill),
        ]
        .width(Fill)
        .height(Fill),
    )
    .on_press(Message::DismissBurnination);

    opaque(
        container(stack![anim_stack, hud_layer].width(Fill).height(Fill))
            .width(Fill)
            .height(Fill)
            .id("burnination-overlay"),
    )
}

fn rate_pill<'a>(label: &'a str, theme: DesktopTheme, alpha: f32) -> Element<'a, Message> {
    let (bg, border, ink) = match theme {
        DesktopTheme::Graphite => (
            Color::from_rgb8(39, 29, 24),
            Color::from_rgb8(255, 176, 120),
            Color::from_rgb8(255, 212, 168),
        ),
        DesktopTheme::Midnight => (
            Color::from_rgb8(18, 38, 69),
            Color::from_rgb8(99, 197, 255),
            Color::from_rgb8(212, 241, 255),
        ),
        DesktopTheme::Paper => (
            Color::from_rgb8(253, 242, 236),
            Color::from_rgb8(164, 61, 18),
            Color::from_rgb8(124, 38, 7),
        ),
        DesktopTheme::DreSynth => (
            Color::from_rgb8(28, 6, 62),
            Color::from_rgb8(0, 255, 204),
            Color::from_rgb8(216, 255, 244),
        ),
        DesktopTheme::Pedurple => (
            Color::from_rgb8(42, 30, 66),
            Color::from_rgb8(176, 124, 255),
            Color::from_rgb8(236, 224, 255),
        ),
    };
    container(
        text(label)
            .size(13)
            .font(Font {
                weight: Weight::Bold,
                ..Font::MONOSPACE
            })
            .color(with_alpha(ink, alpha)),
    )
    .padding([6, 12])
    .style(move |_| container::Style {
        background: Some(with_alpha(bg, alpha).into()),
        border: Border {
            width: 1.5,
            color: with_alpha(border, alpha),
            radius: 999.into(),
        },
        ..Default::default()
    })
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live_ctx() -> TriggerCtx {
        TriggerCtx {
            enabled: true,
            motion: true,
            focused: true,
            setup_open: false,
            demo: false,
            capture: false,
            initial_polls_pending: false,
        }
    }

    #[test]
    fn startup_settle_prevents_false_ambush_when_already_above_1m() {
        let t0 = Instant::now();
        let mut b = Burnination::new(t0);
        assert!(
            b.on_observation(Some(600_000.0), live_ctx(), t0 + Duration::from_secs(1))
                .is_none()
        );
        assert!(
            b.on_observation(Some(1_200_000.0), live_ctx(), t0 + Duration::from_secs(2))
                .is_none()
        );
        assert!(!b.is_active());
        assert!(
            b.on_observation(Some(1_200_000.0), live_ctx(), t0 + Duration::from_secs(4))
                .is_none()
        );
        assert!(!b.is_active());
        assert!(
            b.on_observation(Some(800_000.0), live_ctx(), t0 + Duration::from_secs(5))
                .is_none()
        );
        assert!(
            b.on_observation(Some(1_100_000.0), live_ctx(), t0 + Duration::from_secs(6))
                .is_none()
        );
        assert!(
            b.on_observation(Some(700_000.0), live_ctx(), t0 + Duration::from_secs(7))
                .is_none()
        );
        let cmd = b.on_observation(Some(1_050_000.0), live_ctx(), t0 + Duration::from_secs(8));
        assert!(cmd.is_some());
        assert!(b.is_active());
        assert!(b.is_animating());
    }

    #[test]
    fn hysteresis_cooldown_and_stale_nan_reads_never_rearm() {
        let t0 = Instant::now();
        let mut b = Burnination::new(t0);
        assert!(
            b.on_observation(Some(100_000.0), live_ctx(), t0 + Duration::from_secs(4))
                .is_none()
        );
        let cmd = b
            .on_observation(Some(1_250_000.0), live_ctx(), t0 + Duration::from_secs(5))
            .expect("should trigger on first 1M+ crossing");
        assert_eq!(cmd.duration, ANIMATED_DURATION);
        assert!(b.on_frame(t0 + Duration::from_secs(12)));
        assert!(!b.is_active());
        assert!(!b.is_animating());

        for bad in [
            None,
            Some(f64::NAN),
            Some(f64::INFINITY),
            Some(f64::NEG_INFINITY),
            Some(-50.0),
        ] {
            assert!(
                b.on_observation(bad, live_ctx(), t0 + Duration::from_secs(13))
                    .is_none()
            );
        }
        assert!(
            b.on_observation(Some(200_000.0), live_ctx(), t0 + Duration::from_secs(20))
                .is_none()
        );
        assert!(
            b.on_observation(Some(1_500_000.0), live_ctx(), t0 + Duration::from_secs(21))
                .is_none()
        );
        assert!(!b.is_active());

        assert!(
            b.on_observation(Some(500_000.0), live_ctx(), t0 + Duration::from_secs(920))
                .is_none()
        );
        assert!(
            b.on_observation(Some(1_100_000.0), live_ctx(), t0 + Duration::from_secs(921))
                .is_some()
        );
        assert!(b.is_active());
    }

    #[test]
    fn reduced_motion_deadline_and_suppression_guards() {
        let t0 = Instant::now();
        let mut b = Burnination::new(t0);
        assert!(
            b.on_observation(Some(50_000.0), live_ctx(), t0 + Duration::from_secs(4))
                .is_none()
        );

        for bad_ctx in [
            TriggerCtx {
                enabled: false,
                ..live_ctx()
            },
            TriggerCtx {
                capture: true,
                ..live_ctx()
            },
            TriggerCtx {
                demo: true,
                ..live_ctx()
            },
            TriggerCtx {
                setup_open: true,
                ..live_ctx()
            },
            TriggerCtx {
                focused: false,
                ..live_ctx()
            },
        ] {
            let mut copy = b.clone();
            assert!(
                copy.on_observation(Some(1_300_000.0), bad_ctx, t0 + Duration::from_secs(5))
                    .is_none()
            );
            assert!(!copy.is_active());
        }

        let static_ctx = TriggerCtx {
            motion: false,
            ..live_ctx()
        };
        let cmd = b
            .on_observation(Some(1_150_000.0), static_ctx, t0 + Duration::from_secs(5))
            .expect("static reduced-motion card");
        assert!(b.is_active());
        assert!(!b.is_animating());
        assert!(!b.on_expired(cmd.generation + 99, t0 + Duration::from_secs(10)));
        assert!(b.is_active());
        assert!(b.on_expired(cmd.generation, t0 + Duration::from_secs(10)));
        assert!(!b.is_active());
    }

    #[test]
    fn preview_bypasses_and_restores_armed_state_and_motion_off_stops_ticks() {
        let t0 = Instant::now();
        let mut b = Burnination::new(t0);
        assert!(
            b.on_observation(Some(50_000.0), live_ctx(), t0 + Duration::from_secs(4))
                .is_none()
        );

        let cmd = b.trigger_preview(Some(400_000.0), true, t0 + Duration::from_secs(5));
        assert!(b.is_active());
        assert!(b.is_animating());
        assert!(b.active().unwrap().peak_label.contains("Preview"));

        b.on_motion_changed(false);
        assert!(b.is_active());
        assert!(!b.is_animating());
        assert!(b.on_expired(cmd.generation, t0 + Duration::from_secs(12)));
        assert!(!b.is_active());

        assert!(
            b.on_observation(Some(1_200_000.0), live_ctx(), t0 + Duration::from_secs(13))
                .is_some()
        );
    }

    #[test]
    fn uniform_layout_hero_sprite_and_badge_bounds() {
        assert_eq!(std::mem::size_of::<SplashUniform>(), 96);
        let (w, h, px) = icon::decode(icon::HERO_SPLASH);
        assert_eq!((w, h), (601, 768));
        assert_eq!(px.len(), (w * h * 4) as usize);
        let huge = format_burn_badge(f64::MAX, false);
        assert_eq!(huge, ">999B tok/min");
        assert!(huge.len() <= 24);
        assert_eq!(format_burn_badge(2_500_000_000.0, false), "2.5B tok/min");
        assert_eq!(
            format_burn_badge(1_420_000.0, true),
            "1.42M tok/min · Preview"
        );
    }
}
