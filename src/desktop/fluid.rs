//! Shared 2D GPU Navier-Stokes Eulerian fluid simulator for Trogdor fire surfaces
//! (Usage hearth + 1M+ tok/min Burnination flamethrower).
//!
//! Enforces INV-FIRE-01..06:
//! - WebGPU Core portable write-only storage textures (`Rgba16Float` vel/scalar, `R32Float` pressure).
//! - Normalized temperature with implicit Stefan-Boltzmann T^4 cooling & finite clamps.
//! - MacCormack error-corrected advection + strong vorticity confinement for crisp licking flames.
//! - Pre-cached bind groups (zero per-frame allocations) and deterministic warmup.

use iced::wgpu;

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct SimParams {
    pub width: u32,
    pub height: u32,
    pub mode: u32,
    pub step_index: u32,

    pub dt: f32,
    pub time: f32,
    pub intensity: f32,
    pub buoyancy: f32,

    pub vorticity_eps: f32,
    pub cooling_k: f32,
    pub fuel_burn: f32,
    pub vel_damping: f32,

    pub emitter_x: f32,
    pub emitter_y: f32,
    pub dir_x: f32,
    pub dir_y: f32,

    pub jet_speed: f32,
    pub jet_radius: f32,
    pub shockwave: f32,
    pub curl_noise: f32,

    // Bytes 80..96: Swept invisible-stick capsule endpoints in sim UV [0..1]x[0..1] (y=0 floor, y=1 top)
    pub stick_x: f32,
    pub stick_y: f32,
    pub prev_stick_x: f32,
    pub prev_stick_y: f32,

    // Bytes 96..112: Stick velocity (sim cells/sec, +y UP), radius (sim-Y UV), active weight [0..1]
    pub stick_vx: f32,
    pub stick_vy: f32,
    pub stick_radius: f32,
    pub stick_active: f32,

    // Bytes 112..128: Interactive mouse-click "blowing on flames" air-jet envelope [0..1] & radius
    pub blow_strength: f32,
    pub blow_radius: f32,
    pub _pad0: f32,
    pub _pad1: f32,

    // Bytes 128..144: 3D ambient wind airflow vector (direction breeze blows TOWARD, scaled by strength)
    pub wind_x: f32,
    pub wind_y: f32,
    pub wind_z: f32,
    pub wind_strength: f32,
}

/// 3D spherical ambient wind setting for the hearth fire.
///
/// `azimuth_deg` and `elevation_deg` specify the 3D direction the wind blows **FROM**:
/// - `azimuth_deg = 0°` (Behind / North): breeze blows **toward the viewer** (`+Z`).
/// - `azimuth_deg = 90°` (Right / East): breeze blows **from right to left** (`-X`).
/// - `azimuth_deg = 180°` (Front / South): breeze blows **away from the viewer** (`-Z`).
/// - `azimuth_deg = 270°` (Left / West): breeze blows **from left to right** (`+X`).
/// - `elevation_deg > 0°`: breeze blows from above (gently pressing tongues down, `-Y`).
/// - `elevation_deg < 0°`: breeze blows from below (gentle updraft lifting tongues, `+Y`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wind3D {
    pub azimuth_deg: f32,
    pub elevation_deg: f32,
    pub strength: f32,
}

impl Default for Wind3D {
    fn default() -> Self {
        Self::CALM
    }
}

impl Wind3D {
    pub const CALM: Self = Self {
        azimuth_deg: 270.0,
        elevation_deg: 0.0,
        strength: 0.0,
    };

    pub fn from_direction(azimuth_deg: f32, elevation_deg: f32, strength: f32) -> Self {
        Self {
            azimuth_deg,
            elevation_deg,
            strength,
        }
        .sanitized()
    }

    pub fn sanitized(self) -> Self {
        let az = if self.azimuth_deg.is_finite() {
            self.azimuth_deg.rem_euclid(360.0)
        } else {
            270.0
        };
        let el = if self.elevation_deg.is_finite() {
            self.elevation_deg.clamp(-45.0, 45.0)
        } else {
            0.0
        };
        let s = if self.strength.is_finite() {
            self.strength.clamp(0.0, 1.0)
        } else {
            0.0
        };
        Self {
            azimuth_deg: az,
            elevation_deg: el,
            strength: s,
        }
    }

    pub fn is_active(self) -> bool {
        self.sanitized().strength > 0.01
    }

    /// 3D airflow vector `(wx, wy, wz)` in the direction the breeze travels (scaled by `strength`):
    /// `+x` right, `+y` up, `+z` toward viewer (`-z` away into depth).
    pub fn flow_vector(self) -> (f32, f32, f32) {
        let w = self.sanitized();
        if w.strength <= 0.001 {
            return (0.0, 0.0, 0.0);
        }
        let az = w.azimuth_deg.to_radians();
        let el = w.elevation_deg.to_radians();
        let cos_el = el.cos();
        let wx = -az.sin() * cos_el * w.strength;
        let wy = -el.sin() * w.strength;
        let wz = az.cos() * cos_el * w.strength;
        (wx, wy, wz)
    }

    pub fn cardinal_label(self) -> &'static str {
        let az = self.sanitized().azimuth_deg;
        match ((az + 22.5).rem_euclid(360.0) / 45.0) as u32 {
            0 => "Behind",
            1 => "Back-Right",
            2 => "Right",
            3 => "Front-Right",
            4 => "Front",
            5 => "Front-Left",
            6 => "Left",
            _ => "Back-Left",
        }
    }

    pub fn short_summary(self) -> String {
        let w = self.sanitized();
        if w.strength <= 0.01 {
            return "Calm".into();
        }
        let pace = if w.strength < 0.35 {
            "light"
        } else if w.strength < 0.72 {
            "gentle"
        } else {
            "steady"
        };
        let dir = w.cardinal_label();
        let depth_hint = match dir {
            "Behind" => " · toward you",
            "Front" => " · away",
            _ => "",
        };
        if w.elevation_deg.abs() >= 8.0 {
            let pitch = if w.elevation_deg > 0.0 {
                format!(" · +{:.0}° down", w.elevation_deg)
            } else {
                format!(" · {:.0}° up", w.elevation_deg.abs())
            };
            format!("From {dir}{depth_hint}{pitch} ({pace})")
        } else {
            format!("From {dir}{depth_hint} ({pace})")
        }
    }

    pub fn bits_key(self) -> (u32, u32, u32) {
        let w = self.sanitized();
        (
            w.azimuth_deg.to_bits(),
            w.elevation_deg.to_bits(),
            w.strength.to_bits(),
        )
    }
}

/// Interactive pointer capsule parameters (hover parting + click/hold-drag blowing) for one substep.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StickInput {
    pub x: f32,
    pub y: f32,
    pub prev_x: f32,
    pub prev_y: f32,
    pub vx: f32,
    pub vy: f32,
    pub radius: f32,
    pub active: f32,
    /// Click/hold breath-jet envelope `[0..1]` (0 = gentle hover stick, >0 = actively blowing on fire).
    pub blow: f32,
    /// Isotropic air-jet radius in sim-Y UV units when `blow > 0`.
    pub blow_radius: f32,
}

/// Deterministic capture-only stick fixture mode for GPU proof renders (`--capture-stick`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, clap::ValueEnum)]
pub enum CaptureStick {
    /// Stationary invisible stick held inside the flames (V-parting cleft + twin shoulder curls).
    Part,
    /// Continuous diagonal sweep through the flames (wake momentum + swirling vortex eddies).
    Sweep,
    /// Active mouse-down "blowing on the flames" gust depressing & fanning the fire outward.
    Blow,
}

/// Maps widget-local cursor coordinates `(local_x, local_y)` into fluid simulation UV `[0..1]x[0..1]`
/// (`sim_v = 0` is floor, `sim_v = 1` is ceiling), matching `flame.wgsl`'s `auto_wide` stage and
/// `burnination.wgsl`'s full viewport identically (INV-STICK-01).
///
/// Returns `None` when the cursor is outside the active fire stage (e.g. left 50% KPI clear zone).
/// Also returns a smooth entry feather weight `[0..1]` near the left boundary of wide cards.
pub fn cursor_to_sim_uv(
    local_x: f32,
    local_y: f32,
    width: f32,
    height: f32,
    full_stage: bool,
) -> Option<(f32, f32, f32)> {
    if !local_x.is_finite()
        || !local_y.is_finite()
        || !width.is_finite()
        || !height.is_finite()
        || width < 1.0
        || height < 1.0
    {
        return None;
    }
    let uv_x = local_x / width;
    let uv_y = local_y / height;
    if !(0.0..=1.0).contains(&uv_x) || !(0.0..=1.0).contains(&uv_y) {
        return None;
    }
    let (x_min, x_max, auto_wide) = if full_stage {
        (0.0, 1.0, 0.0)
    } else {
        let aspect = (width / height).clamp(0.1, 16.0);
        let t = ((aspect - 1.75) / 0.50).clamp(0.0, 1.0);
        let aw = t * t * (3.0 - 2.0 * t); // exact WGSL smoothstep(1.75, 2.25, aspect)
        (0.50 * aw, 1.0 - 0.01 * aw, aw)
    };
    if uv_x < x_min || uv_x > x_max {
        return None;
    }
    let sim_u = ((uv_x - x_min) / (x_max - x_min).max(0.12)).clamp(0.0, 1.0);
    let sim_v = (1.0 - uv_y).clamp(0.0, 1.0);
    // Feather stick entry smoothly across the left KPI boundary on wide cards so gliding in never pops.
    let edge_t = (sim_u / 0.07).clamp(0.0, 1.0);
    let left_feather = edge_t * edge_t * (3.0 - 2.0 * edge_t);
    let weight = 1.0 - auto_wide * (1.0 - left_feather);
    Some((sim_u, sim_v, weight.clamp(0.0, 1.0)))
}

/// Deterministic scripted `StickInput` for headless GPU capture proof (INV-STICK-05).
pub fn capture_stick_input(
    mode: CaptureStick,
    is_flamethrower: bool,
    step_idx: u32,
    total_steps: u32,
    dt: f32,
    config: SimConfig,
) -> StickInput {
    let dt_safe = dt.clamp(0.002, 0.033);
    let radius = if is_flamethrower { 0.048 } else { 0.068 };
    match mode {
        CaptureStick::Part => {
            let active_window = 22u32.min(total_steps);
            let start = total_steps.saturating_sub(active_window);
            if step_idx < start {
                return StickInput::default();
            }
            let (x, y) = if is_flamethrower {
                (0.54, 0.50)
            } else {
                (0.50, 0.34)
            };
            StickInput {
                x,
                y,
                prev_x: x,
                prev_y: y,
                vx: 0.0,
                vy: 0.0,
                radius,
                active: 1.0,
                blow: 0.0,
                blow_radius: 0.0,
            }
        }
        CaptureStick::Sweep => {
            let active_window = 14u32.min(total_steps).max(2);
            let start = total_steps.saturating_sub(active_window);
            if step_idx < start {
                return StickInput::default();
            }
            let local = (step_idx - start) as f32;
            let denom = (active_window.saturating_sub(1)).max(1) as f32;
            let t0 = ((local - 1.0).max(0.0) / denom).clamp(0.0, 1.0);
            let t1 = (local / denom).clamp(0.0, 1.0);
            let ((x0, y0), (x1, y1)) = if is_flamethrower {
                ((0.52, 0.24), (0.52, 0.78))
            } else {
                ((0.24, 0.28), (0.78, 0.54))
            };
            let prev_x = x0 + (x1 - x0) * t0;
            let prev_y = y0 + (y1 - y0) * t0;
            let x = x0 + (x1 - x0) * t1;
            let y = y0 + (y1 - y0) * t1;
            let raw_vx = ((x - prev_x) * config.width as f32) / dt_safe;
            let raw_vy = ((y - prev_y) * config.height as f32) / dt_safe;
            let (vx, vy) = clamp_stick_vel(raw_vx, raw_vy);
            StickInput {
                x,
                y,
                prev_x,
                prev_y,
                vx,
                vy,
                radius,
                active: 1.0,
                blow: 0.0,
                blow_radius: 0.0,
            }
        }
        CaptureStick::Blow => {
            let active_window = 24u32.min(total_steps).max(2);
            let start = total_steps.saturating_sub(active_window);
            if step_idx < start {
                return StickInput::default();
            }
            let local = (step_idx - start) as f32;
            let denom = (active_window.saturating_sub(1)).max(1) as f32;
            let t0 = ((local - 1.0).max(0.0) / denom).clamp(0.0, 1.0);
            let t1 = (local / denom).clamp(0.0, 1.0);
            let ((x0, y0), (x1, y1)) = if is_flamethrower {
                ((0.46, 0.44), (0.58, 0.54))
            } else {
                ((0.36, 0.34), (0.60, 0.38))
            };
            let prev_x = x0 + (x1 - x0) * t0;
            let prev_y = y0 + (y1 - y0) * t0;
            let x = x0 + (x1 - x0) * t1;
            let y = y0 + (y1 - y0) * t1;
            let raw_vx = ((x - prev_x) * config.width as f32) / dt_safe;
            let raw_vy = ((y - prev_y) * config.height as f32) / dt_safe;
            let (vx, vy) = clamp_stick_vel(raw_vx, raw_vy);
            StickInput {
                x,
                y,
                prev_x,
                prev_y,
                vx,
                vy,
                radius,
                active: 1.0,
                blow: 1.0,
                blow_radius: if is_flamethrower { 0.12 } else { 0.155 },
            }
        }
    }
}

fn clamp_stick_vel(vx: f32, vy: f32) -> (f32, f32) {
    if !vx.is_finite() || !vy.is_finite() {
        return (0.0, 0.0);
    }
    const MAX_STICK_SPEED: f32 = 420.0;
    let spd = vx.hypot(vy);
    if spd > MAX_STICK_SPEED {
        let s = MAX_STICK_SPEED / spd;
        (vx * s, vy * s)
    } else {
        (vx, vy)
    }
}

/// Interpolatable start/end endpoints + entry weight for one stepping frame.
#[derive(Debug, Clone, Copy)]
pub struct StickSegment {
    pub start: (f32, f32),
    pub end: (f32, f32),
    pub weight: f32,
}

/// CPU-side stick motion tracker with teleport, page-switch, resize, and multi-substep guards
/// (INV-STICK-02). Owned by GPU shader pipelines (`flame::Pipeline` and `burnination::ShaderPipeline`).
#[derive(Debug, Default)]
pub struct StickTracker {
    surface_id: Option<u64>,
    bounds_px: (u32, u32),
    prev_uv: Option<(f32, f32)>,
}

impl StickTracker {
    pub fn reset(&mut self) {
        self.prev_uv = None;
    }

    /// Synchronize active surface & viewport dimensions. Resets tracked previous position if the
    /// user switched surfaces/generations or resized by more than 8px.
    pub fn sync_surface(&mut self, surface_id: u64, bounds_px: (u32, u32)) {
        let resized = self.bounds_px.0.abs_diff(bounds_px.0) > 8
            || self.bounds_px.1.abs_diff(bounds_px.1) > 8;
        if self.surface_id != Some(surface_id) || resized {
            self.prev_uv = None;
            self.surface_id = Some(surface_id);
            self.bounds_px = bounds_px;
        }
    }

    /// Begin a stepping frame (called ONLY when `steps >= 1` will execute, so 120Hz non-stepping
    /// redraws never swallow pointer displacement!). Returns the start/end endpoints to interpolate
    /// across `steps` substeps. Call `commit()` right after the substep loop.
    pub fn begin_frame(
        &mut self,
        curr: Option<(f32, f32, f32)>,
        raw_dt: f32,
    ) -> Option<StickSegment> {
        let Some((cx, cy, weight)) = curr else {
            self.prev_uv = None;
            return None;
        };
        if !cx.is_finite() || !cy.is_finite() || !weight.is_finite() || weight <= 0.001 {
            self.prev_uv = None;
            return None;
        }
        let start = match self.prev_uv {
            Some((px, py)) if raw_dt <= 0.25 && (cx - px).hypot(cy - py) <= 0.35 => (px, py),
            _ => (cx, cy), // First enter, long pause, or teleport -> stationary tip (zero spike!)
        };
        Some(StickSegment {
            start,
            end: (cx, cy),
            weight: weight.clamp(0.0, 1.0),
        })
    }

    /// Build the interpolated `StickInput` for substep `k` of `steps`.
    pub fn substep_input(
        segment: Option<StickSegment>,
        k: u32,
        steps: u32,
        dt: f32,
        config: SimConfig,
        radius: f32,
    ) -> StickInput {
        let Some(StickSegment {
            start: (sx, sy),
            end: (ex, ey),
            weight,
        }) = segment
        else {
            return StickInput::default();
        };
        let n = steps.max(1) as f32;
        let t0 = (k as f32) / n;
        let t1 = ((k + 1) as f32) / n;
        let prev_x = sx + (ex - sx) * t0;
        let prev_y = sy + (ey - sy) * t0;
        let x = sx + (ex - sx) * t1;
        let y = sy + (ey - sy) * t1;
        let dt_safe = dt.clamp(0.002, 0.033);
        let (vx, vy) = clamp_stick_vel(
            ((x - prev_x) * config.width as f32) / dt_safe,
            ((y - prev_y) * config.height as f32) / dt_safe,
        );
        StickInput {
            x,
            y,
            prev_x,
            prev_y,
            vx,
            vy,
            radius: radius.clamp(0.015, 0.18),
            active: weight.clamp(0.0, 1.0),
            blow: 0.0,
            blow_radius: 0.0,
        }
    }

    /// Commit the cursor endpoint after the simulation substeps finish.
    pub fn commit(&mut self, curr: Option<(f32, f32, f32)>) {
        self.prev_uv = curr
            .and_then(|(x, y, w)| (x.is_finite() && y.is_finite() && w > 0.001).then_some((x, y)));
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SimConfig {
    pub width: u32,
    pub height: u32,
    pub mode: u32,
    pub jacobi_iters: u32,
    pub buoyancy: f32,
    pub vorticity_eps: f32,
    pub cooling_k: f32,
    pub fuel_burn: f32,
    pub vel_damping: f32,
    pub curl_noise: f32,
}

impl SimConfig {
    pub const HEARTH: Self = Self {
        width: 192,
        height: 112,
        mode: 0,
        jacobi_iters: 12,
        buoyancy: 136.0,
        vorticity_eps: 34.0,
        cooling_k: 2.85,
        fuel_burn: 3.6,
        vel_damping: 0.993,
        curl_noise: 34.0,
    };

    /// Higher-resolution 16:9 hearth grid lazily allocated only when fullscreen mode is opened
    /// (~1.7 MiB VRAM, 10 Jacobi iterations -> locked 60 FPS even on 4K/5K Retina displays).
    pub const HEARTH_FULLSCREEN: Self = Self {
        width: 256,
        height: 144,
        mode: 0,
        jacobi_iters: 10,
        buoyancy: 235.0,
        vorticity_eps: 42.0,
        cooling_k: 1.90,
        fuel_burn: 2.85,
        vel_damping: 0.994,
        curl_noise: 40.0,
    };

    pub const FLAMETHROWER: Self = Self {
        width: 288,
        height: 168,
        mode: 1,
        jacobi_iters: 14,
        buoyancy: 24.0,
        vorticity_eps: 34.0,
        cooling_k: 2.35,
        fuel_burn: 3.4,
        vel_damping: 0.988,
        curl_noise: 42.0,
    };
}

#[derive(Debug, Clone, Copy)]
pub struct StepInput {
    pub dt: f32,
    pub time: f32,
    pub intensity: f32,
    pub emitter_x: f32,
    pub emitter_y: f32,
    pub dir_x: f32,
    pub dir_y: f32,
    pub jet_speed: f32,
    pub jet_radius: f32,
    pub shockwave: f32,
    pub stick: StickInput,
    pub wind: Wind3D,
}

impl StepInput {
    pub fn hearth(dt: f32, time: f32, intensity: f32) -> Self {
        Self::hearth_with_stick_and_wind(dt, time, intensity, StickInput::default(), Wind3D::CALM)
    }

    pub fn hearth_with_stick_and_wind(
        dt: f32,
        time: f32,
        intensity: f32,
        stick: StickInput,
        wind: Wind3D,
    ) -> Self {
        Self {
            dt,
            time,
            intensity,
            emitter_x: 0.5,
            emitter_y: 0.055,
            dir_x: 0.0,
            dir_y: 1.0,
            jet_speed: 0.0,
            jet_radius: 0.0,
            shockwave: 0.0,
            stick,
            wind,
        }
    }
}

struct Tex2D {
    _tex: wgpu::Texture,
    view: wgpu::TextureView,
}

impl Tex2D {
    fn new(
        device: &wgpu::Device,
        label: &str,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> Self {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        Self { _tex: tex, view }
    }
}

pub struct FluidSim {
    pub config: SimConfig,
    uniform: wgpu::Buffer,
    lin_sampler: wgpu::Sampler,
    p_clear: wgpu::ComputePipeline,
    p_emit: wgpu::ComputePipeline,
    p_curl: wgpu::ComputePipeline,
    p_vort: wgpu::ComputePipeline,
    p_adv_vel: wgpu::ComputePipeline,
    p_div: wgpu::ComputePipeline,
    p_jacobi: wgpu::ComputePipeline,
    p_proj: wgpu::ComputePipeline,
    p_adv_s_fwd: wgpu::ComputePipeline,
    p_adv_s_mc: wgpu::ComputePipeline,
    _vel: [Tex2D; 2],
    scalar: [Tex2D; 2],
    _pres: [Tex2D; 2],
    _scratch: Tex2D,
    /// Pre-cached normal ping-pong bind groups indexed by `(vel_idx << 2) | (scalar_idx << 1) | pres_idx`
    /// with `aux_in = scratch` and `out = [1-vel, 1-scalar, 1-pres]`.
    bg_main: [wgpu::BindGroup; 8],
    /// Pre-cached forward-predictor bind groups indexed by `(vel_idx << 1) | scalar_idx`
    /// with `scalar_out = scratch` and `aux_in = scalar[1 - scalar_idx]`.
    bg_fwd: [wgpu::BindGroup; 4],
    vel_idx: usize,
    scalar_idx: usize,
    pres_idx: usize,
    step_count: u32,
}

impl FluidSim {
    pub fn new(device: &wgpu::Device, config: SimConfig, label: &str) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(include_str!("fluid_sim.wgsl").into()),
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("FluidSim Params"),
            size: std::mem::size_of::<SimParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let lin_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("FluidSim Linear Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FluidSim BindGroupLayout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba16Float,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba16Float,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::R32Float,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("FluidSim PipelineLayout"),
            bind_group_layouts: &[&bind_layout],
            push_constant_ranges: &[],
        });

        let make_cp = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };

        let w = config.width;
        let h = config.height;
        let vel = [
            Tex2D::new(
                device,
                "Fluid vel 0",
                w,
                h,
                wgpu::TextureFormat::Rgba16Float,
            ),
            Tex2D::new(
                device,
                "Fluid vel 1",
                w,
                h,
                wgpu::TextureFormat::Rgba16Float,
            ),
        ];
        let scalar = [
            Tex2D::new(
                device,
                "Fluid scalar 0",
                w,
                h,
                wgpu::TextureFormat::Rgba16Float,
            ),
            Tex2D::new(
                device,
                "Fluid scalar 1",
                w,
                h,
                wgpu::TextureFormat::Rgba16Float,
            ),
        ];
        let pres = [
            Tex2D::new(device, "Fluid pres 0", w, h, wgpu::TextureFormat::R32Float),
            Tex2D::new(device, "Fluid pres 1", w, h, wgpu::TextureFormat::R32Float),
        ];
        let scratch = Tex2D::new(
            device,
            "Fluid scratch",
            w,
            h,
            wgpu::TextureFormat::Rgba16Float,
        );

        let build_bg = |v_in: &wgpu::TextureView,
                        s_in: &wgpu::TextureView,
                        p_in: &wgpu::TextureView,
                        a_in: &wgpu::TextureView,
                        v_out: &wgpu::TextureView,
                        s_out: &wgpu::TextureView,
                        p_out: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &bind_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(v_in),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(s_in),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(p_in),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(a_in),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::Sampler(&lin_sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: wgpu::BindingResource::TextureView(v_out),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: wgpu::BindingResource::TextureView(s_out),
                    },
                    wgpu::BindGroupEntry {
                        binding: 8,
                        resource: wgpu::BindingResource::TextureView(p_out),
                    },
                ],
            })
        };

        let bg_main = std::array::from_fn(|mask| {
            let vi = (mask >> 2) & 1;
            let si = (mask >> 1) & 1;
            let pi = mask & 1;
            build_bg(
                &vel[vi].view,
                &scalar[si].view,
                &pres[pi].view,
                &scratch.view,
                &vel[1 - vi].view,
                &scalar[1 - si].view,
                &pres[1 - pi].view,
            )
        });
        let bg_fwd = std::array::from_fn(|mask| {
            let vi = (mask >> 1) & 1;
            let si = mask & 1;
            build_bg(
                &vel[vi].view,
                &scalar[si].view,
                &pres[0].view,
                &scalar[1 - si].view,
                &vel[1 - vi].view,
                &scratch.view,
                &pres[1].view,
            )
        });

        Self {
            config,
            uniform,
            lin_sampler,
            p_clear: make_cp("clear_fields"),
            p_emit: make_cp("emit_and_forces"),
            p_curl: make_cp("compute_curl"),
            p_vort: make_cp("vorticity_confinement"),
            p_adv_vel: make_cp("advect_velocity"),
            p_div: make_cp("compute_divergence"),
            p_jacobi: make_cp("jacobi_pressure"),
            p_proj: make_cp("project_velocity"),
            p_adv_s_fwd: make_cp("advect_scalar_fwd"),
            p_adv_s_mc: make_cp("advect_scalar_maccormack"),
            _vel: vel,
            scalar,
            _pres: pres,
            _scratch: scratch,
            bg_main,
            bg_fwd,
            vel_idx: 0,
            scalar_idx: 0,
            pres_idx: 0,
            step_count: 0,
        }
    }

    pub fn scalar_views(&self) -> [&wgpu::TextureView; 2] {
        [&self.scalar[0].view, &self.scalar[1].view]
    }

    pub fn scalar_index(&self) -> usize {
        self.scalar_idx
    }

    pub fn sampler(&self) -> &wgpu::Sampler {
        &self.lin_sampler
    }

    fn workgroups(&self) -> (u32, u32) {
        (
            self.config.width.div_ceil(8),
            self.config.height.div_ceil(8),
        )
    }

    fn main_bg(&self) -> &wgpu::BindGroup {
        &self.bg_main[(self.vel_idx << 2) | (self.scalar_idx << 1) | self.pres_idx]
    }

    fn fwd_bg(&self) -> &wgpu::BindGroup {
        &self.bg_fwd[(self.vel_idx << 1) | self.scalar_idx]
    }

    fn dispatch_one(
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::ComputePipeline,
        bg: &wgpu::BindGroup,
        wg: (u32, u32),
    ) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: None,
            timestamp_writes: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bg, &[]);
        pass.dispatch_workgroups(wg.0, wg.1, 1);
    }

    /// Clears all ping-pong textures cleanly via WGSL compute (INV-FIRE-01).
    pub fn clear(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let params = self.params_for(StepInput::hearth(1.0 / 60.0, 0.0, 0.0));
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&params));
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("FluidSim Clear"),
        });
        let wg = self.workgroups();
        // Clear slot 1s (reading slot 0s), then slot 0s (reading slot 1s), then scratch.
        Self::dispatch_one(&mut encoder, &self.p_clear, &self.bg_main[0], wg);
        Self::dispatch_one(&mut encoder, &self.p_clear, &self.bg_main[7], wg);
        Self::dispatch_one(&mut encoder, &self.p_clear, &self.bg_fwd[0], wg);
        queue.submit(std::iter::once(encoder.finish()));
        self.vel_idx = 0;
        self.scalar_idx = 0;
        self.pres_idx = 0;
        self.step_count = 0;
    }

    fn params_for(&self, input: StepInput) -> SimParams {
        let safe = |v: f32, fallback: f32| if v.is_finite() { v } else { fallback };
        let dx = safe(input.dir_x, 0.0);
        let dy = safe(input.dir_y, 1.0);
        let len = dx.hypot(dy);
        let (ux, uy) = if len.is_finite() && len > 1e-4 {
            (dx / len, dy / len)
        } else {
            (0.0, 1.0)
        };
        let s = input.stick;
        let stick_coords_valid =
            s.x.is_finite() && s.y.is_finite() && s.prev_x.is_finite() && s.prev_y.is_finite();
        let (svx, svy) = clamp_stick_vel(s.vx, s.vy);
        let stick_active = if stick_coords_valid && s.active.is_finite() {
            s.active.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let blow_strength = if stick_coords_valid && s.blow.is_finite() {
            s.blow.clamp(0.0, 1.0)
        } else {
            0.0
        };
        SimParams {
            width: self.config.width,
            height: self.config.height,
            mode: self.config.mode,
            step_index: self.step_count,
            dt: safe(input.dt, 1.0 / 60.0).clamp(0.002, 0.033),
            time: safe(input.time, 0.0).rem_euclid(6000.0),
            intensity: safe(input.intensity, 0.0).clamp(0.0, 1.0),
            buoyancy: self.config.buoyancy,
            vorticity_eps: self.config.vorticity_eps,
            cooling_k: self.config.cooling_k,
            fuel_burn: self.config.fuel_burn,
            vel_damping: self.config.vel_damping,
            emitter_x: safe(input.emitter_x, 0.5).clamp(-0.5, 1.5),
            emitter_y: safe(input.emitter_y, 0.055).clamp(-0.5, 1.5),
            dir_x: ux,
            dir_y: uy,
            jet_speed: safe(input.jet_speed, 0.0).clamp(0.0, 480.0),
            jet_radius: safe(input.jet_radius, 0.03).clamp(0.005, 0.25),
            shockwave: safe(input.shockwave, 0.0).clamp(0.0, 1.0),
            curl_noise: self.config.curl_noise,
            stick_x: safe(s.x, 0.5).clamp(0.0, 1.0),
            stick_y: safe(s.y, 0.5).clamp(0.0, 1.0),
            prev_stick_x: safe(s.prev_x, 0.5).clamp(0.0, 1.0),
            prev_stick_y: safe(s.prev_y, 0.5).clamp(0.0, 1.0),
            stick_vx: svx,
            stick_vy: svy,
            stick_radius: safe(s.radius, 0.068).clamp(0.015, 0.18),
            stick_active,
            blow_strength,
            blow_radius: safe(s.blow_radius, 0.155).clamp(0.05, 0.30),
            _pad0: 0.0,
            _pad1: 0.0,
            wind_x: input.wind.flow_vector().0,
            wind_y: input.wind.flow_vector().1,
            wind_z: input.wind.flow_vector().2,
            wind_strength: input.wind.sanitized().strength,
        }
    }

    /// Advances the 2D Navier-Stokes fire simulation by one fixed substep (zero heap allocations).
    pub fn step(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, input: StepInput) {
        let params = self.params_for(input);
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&params));

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("FluidSim Step"),
        });
        let wg = self.workgroups();

        // 1. Emit fuel/heat + combustion + implicit Stefan-Boltzmann cooling + buoyancy + curl noise
        Self::dispatch_one(&mut encoder, &self.p_emit, self.main_bg(), wg);
        self.vel_idx ^= 1;
        self.scalar_idx ^= 1;

        // 2. Compute scalar curl (vorticity) -> vel.z
        Self::dispatch_one(&mut encoder, &self.p_curl, self.main_bg(), wg);
        self.vel_idx ^= 1;

        // 3. Vorticity confinement -> amplifies rolling eddies!
        Self::dispatch_one(&mut encoder, &self.p_vort, self.main_bg(), wg);
        self.vel_idx ^= 1;

        // 4. RK2 semi-Lagrangian velocity self-advection
        Self::dispatch_one(&mut encoder, &self.p_adv_vel, self.main_bg(), wg);
        self.vel_idx ^= 1;

        // 5. Compute divergence -> vel.w
        Self::dispatch_one(&mut encoder, &self.p_div, self.main_bg(), wg);
        self.vel_idx ^= 1;

        // 6. Jacobi pressure projection iterations (R32Float ping-pong)
        for _ in 0..self.config.jacobi_iters {
            Self::dispatch_one(&mut encoder, &self.p_jacobi, self.main_bg(), wg);
            self.pres_idx ^= 1;
        }

        // 7. Subtract pressure gradient -> divergence-free velocity
        Self::dispatch_one(&mut encoder, &self.p_proj, self.main_bg(), wg);
        self.vel_idx ^= 1;

        // 8a. MacCormack scalar advection step 1: phi_n -> scratch (predictor)
        Self::dispatch_one(&mut encoder, &self.p_adv_s_fwd, self.fwd_bg(), wg);

        // 8b. MacCormack scalar advection step 2: (phi_n, scratch) -> scalar[next]
        Self::dispatch_one(&mut encoder, &self.p_adv_s_mc, self.main_bg(), wg);
        self.scalar_idx ^= 1;

        queue.submit(std::iter::once(encoder.finish()));
        self.step_count = self.step_count.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sim_params_layout_and_grid_vram_stay_bounded() {
        assert_eq!(std::mem::size_of::<SimParams>(), 144);
        let hearth_bytes = SimConfig::HEARTH.width as u64 * SimConfig::HEARTH.height as u64 * 48;
        let hearth_fs_bytes = SimConfig::HEARTH_FULLSCREEN.width as u64
            * SimConfig::HEARTH_FULLSCREEN.height as u64
            * 48;
        let flame_bytes =
            SimConfig::FLAMETHROWER.width as u64 * SimConfig::FLAMETHROWER.height as u64 * 48;
        assert!(hearth_bytes + flame_bytes < 3_500_000);
        assert!(hearth_fs_bytes < 2_000_000);
        assert_eq!(SimConfig::HEARTH.width % 8, 0);
        assert_eq!(SimConfig::HEARTH.height % 8, 0);
        assert_eq!(SimConfig::HEARTH_FULLSCREEN.width % 8, 0);
        assert_eq!(SimConfig::HEARTH_FULLSCREEN.height % 8, 0);
        assert_eq!(SimConfig::FLAMETHROWER.width % 8, 0);
        assert_eq!(SimConfig::FLAMETHROWER.height % 8, 0);
    }

    #[test]
    fn wind3d_flow_vectors_orient_in_3d_and_sanitize_hostile_values() {
        assert_eq!(Wind3D::CALM.flow_vector(), (0.0, 0.0, 0.0));
        assert!(!Wind3D::CALM.is_active());

        // From Left (270°) -> blows Right (+x).
        let (wx, wy, wz) = Wind3D::from_direction(270.0, 0.0, 0.5).flow_vector();
        assert!((wx - 0.5).abs() < 1e-4 && wy.abs() < 1e-4 && wz.abs() < 1e-4);

        // From Right (90°) -> blows Left (-x).
        let (wx, _, _) = Wind3D::from_direction(90.0, 0.0, 0.6).flow_vector();
        assert!((wx + 0.6).abs() < 1e-4);

        // From Behind (0°) -> blows Toward viewer (+z).
        let (wx, wy, wz) = Wind3D::from_direction(0.0, 0.0, 0.7).flow_vector();
        assert!(wx.abs() < 1e-4 && wy.abs() < 1e-4 && (wz - 0.7).abs() < 1e-4);

        // From Front (180°) -> blows Away from viewer (-z).
        let (_, _, wz) = Wind3D::from_direction(180.0, 0.0, 0.8).flow_vector();
        assert!((wz + 0.8).abs() < 1e-4);

        // Positive elevation (+30° from above) -> downward draft (-y).
        let (_, wy_down, _) = Wind3D::from_direction(270.0, 30.0, 1.0).flow_vector();
        assert!((wy_down + 0.5).abs() < 1e-4);

        // Negative elevation (-30° from below) -> upward draft (+y).
        let (_, wy_up, _) = Wind3D::from_direction(270.0, -30.0, 1.0).flow_vector();
        assert!((wy_up - 0.5).abs() < 1e-4);

        // Hostile NaN/Inf inputs sanitize safely to finite bounded values.
        let hostile = Wind3D::from_direction(f32::NAN, f32::INFINITY, f32::INFINITY);
        let (hx, hy, hz) = hostile.flow_vector();
        assert!(hx.is_finite() && hy.is_finite() && hz.is_finite());
        assert_eq!(hostile.strength, 0.0);
    }

    #[test]
    fn cursor_to_sim_uv_respects_auto_wide_kpi_clear_zone_and_y_flip() {
        // Wide Usage pace card (320 x 122 => aspect 2.62 => auto_wide = 1.0, x_min = 0.50, x_max = 0.99).
        assert_eq!(cursor_to_sim_uv(80.0, 61.0, 320.0, 122.0, false), None);
        assert_eq!(cursor_to_sim_uv(159.0, 61.0, 320.0, 122.0, false), None);
        assert_eq!(cursor_to_sim_uv(f32::NAN, 61.0, 320.0, 122.0, false), None);
        // Right half maps linearly into [0..1], with y flipped (top=0 -> sim_v=1, bottom=122 -> sim_v=0).
        let (u, v, w) = cursor_to_sim_uv(240.0, 30.5, 320.0, 122.0, false).unwrap();
        assert!((u - ((0.75 - 0.50) / 0.49)).abs() < 1e-4);
        assert!((v - 0.75).abs() < 1e-4);
        assert_eq!(w, 1.0);
        // Just inside the left fire edge: feathered gently instead of popping.
        let (u_edge, _, w_edge) = cursor_to_sim_uv(162.0, 61.0, 320.0, 122.0, false).unwrap();
        assert!(u_edge < 0.05);
        assert!(w_edge > 0.0 && w_edge < 0.6);

        // Full stage (Burnination splash): entire viewport maps directly.
        let (fu, fv, fw) = cursor_to_sim_uv(220.0, 540.0, 1100.0, 720.0, true).unwrap();
        assert!((fu - 0.2).abs() < 1e-4);
        assert!((fv - 0.25).abs() < 1e-4);
        assert_eq!(fw, 1.0);
    }

    #[test]
    fn stick_tracker_guards_first_enter_teleport_surface_switch_and_multistep() {
        let mut tracker = StickTracker::default();
        tracker.sync_surface(0, (320, 122));

        // 1. First enter emits stationary tip (zero velocity spike).
        let seg1 = tracker.begin_frame(Some((0.40, 0.35, 1.0)), 1.0 / 60.0);
        let s1 = StickTracker::substep_input(seg1, 0, 1, 1.0 / 60.0, SimConfig::HEARTH, 0.068);
        assert_eq!(s1.vx, 0.0);
        assert_eq!(s1.vy, 0.0);
        assert_eq!(s1.active, 1.0);
        tracker.commit(Some((0.40, 0.35, 1.0)));

        // 2. Smooth rightward + upward sweep across 2 substeps interpolates cleanly and caps velocity <= 420.
        let seg2 = tracker.begin_frame(Some((0.55, 0.45, 1.0)), 2.0 / 60.0);
        let sub0 = StickTracker::substep_input(seg2, 0, 2, 1.0 / 60.0, SimConfig::HEARTH, 0.068);
        let sub1 = StickTracker::substep_input(seg2, 1, 2, 1.0 / 60.0, SimConfig::HEARTH, 0.068);
        assert!((sub0.x - sub1.prev_x).abs() < 1e-5);
        assert!(sub0.vx > 0.0 && sub0.vy > 0.0);
        assert!(sub0.vx.hypot(sub0.vy) <= 420.001);
        tracker.commit(Some((0.55, 0.45, 1.0)));

        // 3. Teleport > 0.35 UV resets to stationary (zero explosion spike!).
        let seg_jump = tracker.begin_frame(Some((0.95, 0.85, 1.0)), 1.0 / 60.0);
        let sj = StickTracker::substep_input(seg_jump, 0, 1, 1.0 / 60.0, SimConfig::HEARTH, 0.068);
        assert_eq!(sj.vx, 0.0);
        assert_eq!(sj.vy, 0.0);
        tracker.commit(Some((0.95, 0.85, 1.0)));

        // 4. Switching surface resets prev_uv cleanly.
        tracker.sync_surface(1, (420, 62));
        let seg_sw = tracker.begin_frame(Some((0.90, 0.80, 1.0)), 1.0 / 60.0);
        let ssw = StickTracker::substep_input(seg_sw, 0, 1, 1.0 / 60.0, SimConfig::HEARTH, 0.072);
        assert_eq!(ssw.vx, 0.0);
        assert_eq!(ssw.vy, 0.0);
        tracker.commit(Some((0.90, 0.80, 1.0)));

        // 5. Same-surface resize > 8px resets prev_uv cleanly.
        tracker.sync_surface(1, (440, 62));
        let seg_rsz = tracker.begin_frame(Some((0.86, 0.78, 1.0)), 1.0 / 60.0);
        let srsz = StickTracker::substep_input(seg_rsz, 0, 1, 1.0 / 60.0, SimConfig::HEARTH, 0.072);
        assert_eq!(srsz.vx, 0.0);
        assert_eq!(srsz.vy, 0.0);
        tracker.commit(Some((0.86, 0.78, 1.0)));

        // 6. Long pause (> 0.25s) resets to stationary tip.
        let seg_pause = tracker.begin_frame(Some((0.80, 0.72, 1.0)), 0.40);
        let sp = StickTracker::substep_input(seg_pause, 0, 1, 1.0 / 60.0, SimConfig::HEARTH, 0.072);
        assert_eq!(sp.vx, 0.0);
        assert_eq!(sp.vy, 0.0);
        tracker.commit(Some((0.80, 0.72, 1.0)));

        // 7. Cursor exit (None) clears prev_uv so re-entry never bridges across the exit.
        assert!(tracker.begin_frame(None, 1.0 / 60.0).is_none());
        let seg_re = tracker.begin_frame(Some((0.75, 0.70, 1.0)), 1.0 / 60.0);
        let sre = StickTracker::substep_input(seg_re, 0, 1, 1.0 / 60.0, SimConfig::HEARTH, 0.072);
        assert_eq!(sre.vx, 0.0);
        assert_eq!(sre.vy, 0.0);
    }

    #[test]
    fn capture_stick_fixtures_stay_bounded_and_finite() {
        for mode in [CaptureStick::Part, CaptureStick::Sweep, CaptureStick::Blow] {
            for is_flamethrower in [false, true] {
                let cfg = if is_flamethrower {
                    SimConfig::FLAMETHROWER
                } else {
                    SimConfig::HEARTH
                };
                let mut any_active = false;
                for k in 0..56 {
                    let s = capture_stick_input(mode, is_flamethrower, k, 56, 1.0 / 60.0, cfg);
                    assert!(s.x.is_finite() && s.y.is_finite());
                    assert!(s.vx.hypot(s.vy) <= 420.001);
                    if s.active > 0.5 {
                        any_active = true;
                    }
                }
                assert!(any_active);
            }
        }
    }
}
