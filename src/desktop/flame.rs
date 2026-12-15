//! Real-time 2D GPU Navier-Stokes + Vorticity Confinement + MacCormack + Planckian Blackbody
//! hearth fire renderer (`wgpu` compute + premultiplied alpha fragment composite).
use super::fluid::{
    CaptureStick, FluidSim, SimConfig, StepInput, StickTracker, Wind3D, capture_stick_input,
    cursor_to_sim_uv,
};
use iced::{Color, Element, Length, Point, Rectangle, mouse, wgpu, widget::shader};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use trogdor::model::DesktopTheme;

const FIXED_DT: f32 = 1.0 / 60.0;
const MAX_FLAME_SLOTS: usize = 16;
const MAX_SIM_SUBSTEPS: u32 = 2;

/// Advance a fixed-timestep accumulator (`fixed_dt`, e.g. `1.0 / 60.0`) by `raw_dt` seconds,
/// clamping accumulated debt to `max_steps * fixed_dt` to prevent spiral-of-death after stalls
/// and skipping redundant Navier-Stokes passes on 120 Hz / 240 Hz / mouse-hover redraws.
pub(super) fn advance_fixed_timestep(
    accum: f32,
    raw_dt: f32,
    fixed_dt: f32,
    max_steps: u32,
) -> (u32, f32) {
    let base = if accum.is_finite() {
        accum.max(0.0)
    } else {
        0.0
    };
    if !raw_dt.is_finite()
        || raw_dt <= 0.0
        || !fixed_dt.is_finite()
        || fixed_dt <= 0.0
        || max_steps == 0
    {
        return (0, base);
    }
    let max_debt = fixed_dt * (max_steps as f32) + fixed_dt * 0.999;
    let total = (base + raw_dt).min(max_debt);
    let steps = ((total / fixed_dt).floor() as u32).min(max_steps);
    let rem = (total - (steps as f32) * fixed_dt).max(0.0);
    (steps, rem)
}
/// Slows hearth simulation clock so tongues roll lazily like a real campfire/hearth.
const HEARTH_TIME_SCALE: f32 = 0.56;
const HEARTH_SIM_DT: f32 = FIXED_DT * HEARTH_TIME_SCALE;
const WARMUP_STEPS: u32 = 84;
const LIVE_WARMUP_STEPS: u32 = 56;
const SURFACE_USAGE_HEARTH: u64 = 0;
const SURFACE_SETTINGS_STRIP: u64 = 1;
const SURFACE_FULLSCREEN_HEARTH: u64 = 2;

#[derive(Debug, Default)]
pub struct PointerState {
    blowing: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct Flame {
    pub time: f32,
    pub intensity: f32,
    pub theme: DesktopTheme,
    /// When true (Settings preview strip or Fullscreen hearth), fills the entire widget width
    /// instead of reserving the left 50% KPI clear zone on wide Usage cards.
    pub full_stage: bool,
    /// When true, uses the higher-resolution 16:9 fullscreen fluid grid + volumetric edge detail.
    pub fullscreen: bool,
    /// When true (headless capture or reduced-motion static frame), runs a deterministic
    /// fixed-dt warmup latched by `(time, intensity, capture_stick, wind)` instead of continuous stepping.
    pub frozen: bool,
    /// Distinct surface ID so switching Usage <-> Settings <-> Fullscreen resets pointer stick history cleanly.
    pub surface_id: u64,
    /// Mapped cursor position in sim UV `[0..1]x[0..1]` + entry feather weight, populated in `draw()`.
    pub cursor_uv: Option<(f32, f32, f32)>,
    /// True while the user is clicking & holding left mouse over the flames ("blowing on the fire").
    pub blowing: bool,
    /// Optional deterministic capture-only stick fixture (`--capture-stick`).
    pub capture_stick: Option<CaptureStick>,
    /// 3D spherical ambient wind breeze direction & strength.
    pub wind: Wind3D,
    /// Hearth streak visual upgrade tier (`0` = standard, `1` = 7d Embers, `2` = 30d Golden Core,
    /// `3` = 100d Dragon Breath).
    pub streak_tier: u8,
}

impl Flame {
    pub fn hearth(time: f32, intensity: f32, theme: DesktopTheme, frozen: bool) -> Self {
        Self {
            time,
            intensity,
            theme,
            full_stage: false,
            fullscreen: false,
            frozen,
            surface_id: SURFACE_USAGE_HEARTH,
            cursor_uv: None,
            blowing: false,
            capture_stick: None,
            wind: Wind3D::CALM,
            streak_tier: 0,
        }
    }

    pub fn fullscreen_hearth(time: f32, intensity: f32, theme: DesktopTheme, frozen: bool) -> Self {
        Self {
            time,
            intensity,
            theme,
            full_stage: true,
            fullscreen: true,
            frozen,
            surface_id: SURFACE_FULLSCREEN_HEARTH,
            cursor_uv: None,
            blowing: false,
            capture_stick: None,
            wind: Wind3D::CALM,
            streak_tier: 0,
        }
    }

    pub fn settings_hearth(time: f32, intensity: f32, theme: DesktopTheme, frozen: bool) -> Self {
        Self {
            time,
            intensity,
            theme,
            full_stage: false,
            fullscreen: false,
            frozen,
            surface_id: SURFACE_SETTINGS_STRIP,
            cursor_uv: None,
            blowing: false,
            capture_stick: None,
            wind: Wind3D::CALM,
            streak_tier: 0,
        }
    }

    pub fn with_capture_stick(mut self, stick: Option<CaptureStick>) -> Self {
        self.capture_stick = stick;
        self
    }

    pub fn with_wind(mut self, wind: Wind3D) -> Self {
        self.wind = wind.sanitized();
        self
    }

    #[allow(dead_code)]
    pub fn with_streak_tier(mut self, tier: u8) -> Self {
        self.streak_tier = tier.min(3);
        self
    }

    fn map_live_cursor(&self, cursor: mouse::Cursor, bounds: Rectangle) -> Option<(f32, f32, f32)> {
        if self.frozen {
            return None;
        }
        let pos = cursor.position_in(bounds)?;
        let (u, v, w) =
            cursor_to_sim_uv(pos.x, pos.y, bounds.width, bounds.height, self.full_stage)?;
        // Keep the right-hand `Live` pill on the 62px Settings preview strip calm on hover/click.
        let over_settings_live_pill =
            self.surface_id == SURFACE_SETTINGS_STRIP && u > 0.78 && v > 0.34;
        (!over_settings_live_pill).then_some((u, v, w))
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct BurnUniform {
    time: f32,
    intensity: f32,
    width: f32,
    height: f32,
    theme_mode: f32,
    is_srgb: f32,
    scale_factor: f32,
    full_stage: f32,
    wind_x: f32,
    wind_y: f32,
    wind_z: f32,
    fullscreen_mode: f32,
    streak_tier: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
}

fn sanitize_streak_tier(tier: u8) -> f32 {
    f32::from(tier.min(3))
}

fn sanitize_intensity(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn sanitize_time(t: f32) -> f32 {
    if t.is_finite() {
        t.rem_euclid(6000.0)
    } else {
        0.0
    }
}

fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale.clamp(0.5, 8.0)
    } else {
        1.0
    }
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

impl Flame {
    fn uniform(&self, bounds: Rectangle, scale_factor: f32, is_srgb: bool) -> BurnUniform {
        let scale = sanitize_scale(scale_factor);
        let phys_w = if bounds.width.is_finite() {
            (bounds.width * scale).clamp(1.0, 16384.0)
        } else {
            1.0
        };
        let phys_h = if bounds.height.is_finite() {
            (bounds.height * scale).clamp(1.0, 16384.0)
        } else {
            1.0
        };
        let (wind_x, wind_y, wind_z) = self.wind.flow_vector();
        BurnUniform {
            time: sanitize_time(self.time * HEARTH_TIME_SCALE),
            intensity: sanitize_intensity(self.intensity),
            width: phys_w,
            height: phys_h,
            theme_mode: theme_mode(self.theme),
            is_srgb: if is_srgb { 1.0 } else { 0.0 },
            scale_factor: scale,
            full_stage: if self.full_stage { 1.0 } else { 0.0 },
            wind_x,
            wind_y,
            wind_z,
            fullscreen_mode: if self.fullscreen { 1.0 } else { 0.0 },
            streak_tier: sanitize_streak_tier(self.streak_tier),
            _pad0: 0.0,
            _pad1: 0.0,
            _pad2: 0.0,
        }
    }

    fn should_draw(&self, bounds: Rectangle) -> bool {
        sanitize_intensity(self.intensity) > 0.001
            && bounds.width.is_finite()
            && bounds.height.is_finite()
            && bounds.width >= 1.0
            && bounds.height >= 1.0
    }
}

#[derive(Debug, Clone)]
pub struct FlamePrimitive {
    pub(super) flame: Flame,
    slot: Arc<AtomicUsize>,
}

impl std::ops::Deref for FlamePrimitive {
    type Target = Flame;
    fn deref(&self) -> &Self::Target {
        &self.flame
    }
}

impl<Message> shader::Program<Message> for Flame {
    type State = PointerState;
    type Primitive = FlamePrimitive;

    fn update(
        &self,
        state: &mut Self::State,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<shader::Action<Message>> {
        if self.frozen {
            state.blowing = false;
            return None;
        }
        match event {
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if self.map_live_cursor(cursor, bounds).is_some() {
                    state.blowing = true;
                    return Some(shader::Action::capture());
                }
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | iced::Event::Mouse(mouse::Event::CursorLeft)
            | iced::Event::Window(iced::window::Event::Unfocused) => {
                if state.blowing {
                    state.blowing = false;
                    return Some(shader::Action::request_redraw());
                }
            }
            iced::Event::Mouse(mouse::Event::CursorMoved { .. }) if state.blowing => {
                return Some(shader::Action::request_redraw());
            }
            _ => {}
        }
        None
    }

    fn draw(
        &self,
        state: &Self::State,
        cursor: mouse::Cursor,
        bounds: Rectangle,
    ) -> Self::Primitive {
        let mut out = *self;
        out.cursor_uv = self.map_live_cursor(cursor, bounds);
        out.blowing = !self.frozen && state.blowing && out.cursor_uv.is_some();
        FlamePrimitive {
            flame: out,
            slot: Arc::new(AtomicUsize::new(usize::MAX)),
        }
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if self.frozen {
            return mouse::Interaction::default();
        }
        if state.blowing {
            mouse::Interaction::Grabbing
        } else if self.map_live_cursor(cursor, bounds).is_some() {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }
}

type FrozenLatchKey = (u32, u32, Option<CaptureStick>, (u32, u32, u32));

struct FlameSlot {
    uniform: wgpu::Buffer,
    binds: [wgpu::BindGroup; 2],
    binds_fs: Option<[wgpu::BindGroup; 2]>,
    is_fs: bool,
}

pub struct Pipeline {
    sim: FluidSim,
    sim_fs: Option<FluidSim>,
    render_pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    slots: Vec<FlameSlot>,
    next_slot: usize,
    is_srgb: bool,
    warmed: bool,
    warmed_fs: bool,
    last_time: Option<f32>,
    last_time_fs: Option<f32>,
    sim_accum: f32,
    sim_accum_fs: f32,
    frozen_latch: Option<FrozenLatchKey>,
    frozen_latch_fs: Option<FrozenLatchKey>,
    stick: StickTracker,
    blow_env: f32,
    last_blow_uv: Option<(f32, f32, f32)>,
}

impl Pipeline {
    fn make_binds(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        sim: &FluidSim,
    ) -> [wgpu::BindGroup; 2] {
        let views = sim.scalar_views();
        std::array::from_fn(|i| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(views[i]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(sim.sampler()),
                    },
                ],
            })
        })
    }

    fn ensure_fullscreen_sim(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.sim_fs.is_none() {
            let mut sim = FluidSim::new(
                device,
                SimConfig::HEARTH_FULLSCREEN,
                "Trogdor Fullscreen Hearth FluidSim",
            );
            sim.clear(device, queue);
            for slot in &mut self.slots {
                slot.binds_fs = Some(Self::make_binds(device, &self.layout, &slot.uniform, &sim));
            }
            self.sim_fs = Some(sim);
            self.warmed_fs = false;
            self.last_time_fs = None;
            self.sim_accum_fs = 0.0;
            self.frozen_latch_fs = None;
        }
    }

    fn alloc_slot(&mut self, device: &wgpu::Device, is_fs: bool) -> usize {
        let idx = self.next_slot % MAX_FLAME_SLOTS;
        self.next_slot = self.next_slot.wrapping_add(1);
        if idx >= self.slots.len() {
            let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Burn state slot"),
                size: std::mem::size_of::<BurnUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let binds = Self::make_binds(device, &self.layout, &uniform, &self.sim);
            let binds_fs = self
                .sim_fs
                .as_ref()
                .map(|sim_fs| Self::make_binds(device, &self.layout, &uniform, sim_fs));
            self.slots.push(FlameSlot {
                uniform,
                binds,
                binds_fs,
                is_fs,
            });
            self.slots.len() - 1
        } else {
            let slot = &mut self.slots[idx];
            slot.is_fs = is_fs;
            if is_fs
                && slot.binds_fs.is_none()
                && let Some(sim_fs) = self.sim_fs.as_ref()
            {
                slot.binds_fs = Some(Self::make_binds(
                    device,
                    &self.layout,
                    &slot.uniform,
                    sim_fs,
                ));
            }
            idx
        }
    }
}

impl shader::Pipeline for Pipeline {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let mut sim = FluidSim::new(device, SimConfig::HEARTH, "Trogdor Hearth FluidSim");
        sim.clear(device, queue);

        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Trogdor Planckian Hearth Fire"),
            source: wgpu::ShaderSource::Wgsl(include_str!("flame.wgsl").into()),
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
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let render_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Planckian 2D Fluid Fire"),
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
            sim_fs: None,
            render_pipeline,
            layout,
            slots: Vec::with_capacity(4),
            next_slot: 0,
            is_srgb: format.is_srgb(),
            warmed: false,
            warmed_fs: false,
            last_time: None,
            last_time_fs: None,
            sim_accum: 0.0,
            sim_accum_fs: 0.0,
            frozen_latch: None,
            frozen_latch_fs: None,
            stick: StickTracker::default(),
            blow_env: 0.0,
            last_blow_uv: None,
        }
    }
}

impl shader::Primitive for FlamePrimitive {
    type Pipeline = Pipeline;
    fn prepare(
        &self,
        pipeline: &mut Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &shader::Viewport,
    ) {
        let flame = &self.flame;
        if !flame.should_draw(*bounds) {
            self.slot.store(usize::MAX, Ordering::Release);
            if flame.fullscreen && pipeline.warmed_fs {
                if let Some(sim_fs) = &mut pipeline.sim_fs {
                    sim_fs.clear(device, queue);
                }
                pipeline.warmed_fs = false;
                pipeline.last_time_fs = None;
                pipeline.sim_accum_fs = 0.0;
                pipeline.frozen_latch_fs = None;
            }
            return;
        }

        if flame.fullscreen {
            pipeline.ensure_fullscreen_sim(device, queue);
        }

        let u = flame.uniform(*bounds, viewport.scale_factor(), pipeline.is_srgb);
        let wind = flame.wind.sanitized();
        let (sim, warmed, last_time, sim_accum, frozen_latch) = if flame.fullscreen {
            (
                pipeline.sim_fs.as_mut().expect("fullscreen sim created"),
                &mut pipeline.warmed_fs,
                &mut pipeline.last_time_fs,
                &mut pipeline.sim_accum_fs,
                &mut pipeline.frozen_latch_fs,
            )
        } else {
            (
                &mut pipeline.sim,
                &mut pipeline.warmed,
                &mut pipeline.last_time,
                &mut pipeline.sim_accum,
                &mut pipeline.frozen_latch,
            )
        };

        if flame.frozen {
            // Deterministic headless-capture / reduced-motion pre-warm latched by (time, intensity, stick, wind).
            pipeline.stick.reset();
            pipeline.blow_env = 0.0;
            pipeline.last_blow_uv = None;
            let key = (
                u.time.to_bits(),
                u.intensity.to_bits(),
                flame.capture_stick,
                wind.bits_key(),
            );
            if *frozen_latch != Some(key) {
                sim.clear(device, queue);
                let start_t = (u.time - WARMUP_STEPS as f32 * HEARTH_SIM_DT).max(0.0);
                for k in 0..WARMUP_STEPS {
                    let st = start_t + (k as f32 + 1.0) * HEARTH_SIM_DT;
                    let stick = flame
                        .capture_stick
                        .map(|mode| {
                            capture_stick_input(
                                mode,
                                false,
                                k,
                                WARMUP_STEPS,
                                HEARTH_SIM_DT,
                                sim.config,
                            )
                        })
                        .unwrap_or_default();
                    sim.step(
                        device,
                        queue,
                        StepInput::hearth_with_stick_and_wind(
                            HEARTH_SIM_DT,
                            st,
                            u.intensity,
                            stick,
                            wind,
                        ),
                    );
                }
                *frozen_latch = Some(key);
                *warmed = true;
                *last_time = Some(u.time);
                *sim_accum = 0.0;
            }
        } else {
            *frozen_latch = None;
            let bounds_px = (
                bounds.width.clamp(0.0, 16384.0).round() as u32,
                bounds.height.clamp(0.0, 16384.0).round() as u32,
            );
            pipeline.stick.sync_surface(flame.surface_id, bounds_px);
            let stick_radius = match flame.surface_id {
                SURFACE_SETTINGS_STRIP => 0.074,
                SURFACE_FULLSCREEN_HEARTH => 0.056,
                _ => 0.064,
            };
            let blow_radius = match flame.surface_id {
                SURFACE_SETTINGS_STRIP => 0.175,
                SURFACE_FULLSCREEN_HEARTH => 0.145,
                _ => 0.155,
            };
            if flame.blowing && flame.cursor_uv.is_some() {
                pipeline.last_blow_uv = flame.cursor_uv;
            }
            let effective_cursor = if flame.cursor_uv.is_some() {
                flame.cursor_uv
            } else if pipeline.blow_env > 0.01 {
                pipeline.last_blow_uv
            } else {
                pipeline.stick.reset();
                None
            };
            if !*warmed {
                // First active live frame: pre-warm so slower hearth flames appear fully developed immediately!
                let start_t = (u.time - LIVE_WARMUP_STEPS as f32 * HEARTH_SIM_DT).max(0.0);
                for k in 0..LIVE_WARMUP_STEPS {
                    let st = start_t + (k as f32 + 1.0) * HEARTH_SIM_DT;
                    sim.step(
                        device,
                        queue,
                        StepInput::hearth_with_stick_and_wind(
                            HEARTH_SIM_DT,
                            st,
                            u.intensity,
                            Default::default(),
                            wind,
                        ),
                    );
                }
                *warmed = true;
                *last_time = Some(u.time);
                *sim_accum = 0.0;
                pipeline.stick.commit(effective_cursor);
            } else {
                // Accumulate simulation delta and advance FluidSim strictly in fixed HEARTH_SIM_DT
                // increments (capped at MAX_SIM_SUBSTEPS — INV-FIRE-02).
                let prev = last_time.unwrap_or(u.time);
                let raw_sim_dt = if u.time >= prev {
                    u.time - prev
                } else if prev - u.time > 3000.0 {
                    (6000.0 - prev) + u.time
                } else {
                    0.0
                };
                *last_time = Some(u.time);
                let (steps, rem) =
                    advance_fixed_timestep(*sim_accum, raw_sim_dt, HEARTH_SIM_DT, MAX_SIM_SUBSTEPS);
                *sim_accum = rem;
                if steps > 0 {
                    let wall_dt = (steps as f32) * FIXED_DT;
                    if flame.blowing && flame.cursor_uv.is_some() {
                        pipeline.blow_env = (pipeline.blow_env + wall_dt / 0.055).min(1.0);
                    } else {
                        pipeline.blow_env = (pipeline.blow_env - wall_dt / 0.16).max(0.0);
                        if pipeline.blow_env <= 0.001 {
                            pipeline.last_blow_uv = None;
                        }
                    }
                    let seg = pipeline.stick.begin_frame(effective_cursor, wall_dt);
                    let blow_w = pipeline.blow_env;
                    for k in 0..steps {
                        let back_steps = (steps - 1 - k) as f32;
                        let st = (u.time - rem - back_steps * HEARTH_SIM_DT).rem_euclid(6000.0);
                        let mut stick = StickTracker::substep_input(
                            seg,
                            k,
                            steps,
                            HEARTH_SIM_DT,
                            sim.config,
                            stick_radius,
                        );
                        if blow_w > 0.001 {
                            stick.blow = blow_w * stick.active.clamp(0.25, 1.0);
                            stick.blow_radius = blow_radius;
                        }
                        sim.step(
                            device,
                            queue,
                            StepInput::hearth_with_stick_and_wind(
                                HEARTH_SIM_DT,
                                st,
                                u.intensity,
                                stick,
                                wind,
                            ),
                        );
                    }
                    pipeline.stick.commit(effective_cursor);
                }
            }
        }

        let slot_idx = pipeline.alloc_slot(device, flame.fullscreen);
        queue.write_buffer(&pipeline.slots[slot_idx].uniform, 0, bytemuck::bytes_of(&u));
        self.slot.store(slot_idx, Ordering::Release);
    }

    fn draw(&self, pipeline: &Pipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        let slot_idx = self.slot.load(Ordering::Acquire);
        let Some(slot) = pipeline.slots.get(slot_idx) else {
            return false;
        };
        pass.set_pipeline(&pipeline.render_pipeline);
        if slot.is_fs
            && let (Some(sim_fs), Some(binds_fs)) = (&pipeline.sim_fs, &slot.binds_fs)
        {
            pass.set_bind_group(0, &binds_fs[sim_fs.scalar_index()], &[]);
        } else {
            pass.set_bind_group(0, &slot.binds[pipeline.sim.scalar_index()], &[]);
        }
        pass.draw(0..3, 0..1);
        true
    }
}

#[derive(Debug, Default)]
pub struct WindCompassState {
    dragging: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct WindCompassUniform {
    accent: [f32; 4],
    muted: [f32; 4],
    surface: [f32; 4],
    wind_az_el_str_act: [f32; 4],
    flow_xyz_srgb: [f32; 4],
}

#[derive(Debug, Clone, Copy)]
pub struct WindCompassPrimitive {
    wind: Wind3D,
    accent: Color,
    muted: Color,
    surface: Color,
}

pub struct WindCompassPipeline {
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    bind: wgpu::BindGroup,
    is_srgb: bool,
}

const WIND_COMPASS_WGSL: &str = r#"
struct Compass {
    accent: vec4f,
    muted: vec4f,
    surface: vec4f,
    wind_az_el_str_act: vec4f,
    flow_xyz_srgb: vec4f,
}

@group(0) @binding(0) var<uniform> u: Compass;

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

fn seg_dist(p: vec2f, a: vec2f, b: vec2f) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
    return length(pa - ba * h);
}

fn encode_col(c: vec3f) -> vec3f {
    let cl = clamp(c, vec3f(0.0), vec3f(1.0));
    if (u.flow_xyz_srgb.w > 0.5) {
        return cl;
    }
    return pow(max(cl, vec3f(1e-6)), vec3f(1.0 / 2.2));
}

@fragment fn fragment(in: Vertex) -> @location(0) vec4f {
    // Normalized sphere coordinates [-1..1] with +y DOWN (matching screen coords).
    let p = (in.uv - vec2f(0.5)) * 2.24;
    let r = length(p);
    let aa = 0.036;

    if (r > 1.06) {
        return vec4f(0.0);
    }

    let sphere_mask = 1.0 - smoothstep(1.0 - aa, 1.0 + aa, r);
    let z = sqrt(max(1.0 - r * r, 0.0));
    let normal = vec3f(p.x, -p.y, z);

    // Subtle 3D glass-sphere lighting & Fresnel rim.
    let light_dir = normalize(vec3f(-0.35, 0.55, 0.75));
    let diff = max(dot(normal, light_dir), 0.0);
    let fresnel = pow(1.0 - z, 2.4);

    var col = u.surface.rgb * (0.72 + 0.34 * diff) + u.muted.rgb * (0.14 * fresnel);
    var alpha = 0.84 * sphere_mask;

    // Outer sphere rim.
    let rim = (1.0 - smoothstep(0.015, 0.042, abs(r - 0.985)));
    col = mix(col, mix(u.muted.rgb, u.accent.rgb, 0.25), rim * 0.65);
    alpha = max(alpha, rim * 0.92);

    // 3D wireframe latitude (tilted equator) + longitude meridian + gentle-breeze inner ring.
    let eq_d = abs(length(vec2f(p.x, p.y / 0.36)) - 0.98) * 0.36;
    let mer_d = abs(length(vec2f(p.x / 0.36, p.y)) - 0.98) * 0.36;
    let inner_d = abs(r - 0.55);
    let axis_x = abs(p.y);
    let axis_y = abs(p.x);
    let wire = max(
        max(1.0 - smoothstep(0.012, 0.032, eq_d), 1.0 - smoothstep(0.012, 0.032, mer_d)),
        max(1.0 - smoothstep(0.010, 0.028, inner_d), max(1.0 - smoothstep(0.008, 0.024, axis_x), 1.0 - smoothstep(0.008, 0.024, axis_y)))
    ) * sphere_mask;
    col = mix(col, u.muted.rgb, wire * 0.32);

    // Center hearth ember dot.
    let center_dot = 1.0 - smoothstep(0.055, 0.095, r);
    col = mix(col, u.accent.rgb, center_dot * 0.82);

    let is_active = u.wind_az_el_str_act.w;
    if (is_active > 0.5) {
        let az = u.wind_az_el_str_act.x;
        let el = u.wind_az_el_str_act.y;
        let strength = u.wind_az_el_str_act.z;
        let wz = u.flow_xyz_srgb.z;

        let pin_r = 0.20 + 0.76 * strength;
        let pin = vec2f(sin(az) * pin_r, -cos(az) * pin_r - sin(el) * 0.22);
        let tip_r = 0.28 + 0.56 * strength;
        let tip = vec2f(-sin(az) * tip_r, cos(az) * tip_r + sin(el) * 0.24);

        let depth_scale = clamp(1.0 + wz * 0.35, 0.72, 1.38);
        let arrow_a = clamp(0.78 + wz * 0.22, 0.52, 1.0);

        // Shaft line from origin pin through center toward downwind tip.
        let shaft_d = seg_dist(p, pin, tip);
        let shaft = (1.0 - smoothstep(0.024 * depth_scale, 0.052 * depth_scale, shaft_d)) * sphere_mask;
        col = mix(col, u.accent.rgb, shaft * arrow_a);
        alpha = max(alpha, shaft * 0.96);

        // Crisp downwind arrowhead wings.
        let v = tip - pin;
        let vlen = max(length(v), 1e-4);
        let dir = v / vlen;
        let perp = vec2f(-dir.y, dir.x);
        let head = 0.18 * depth_scale;
        let wing = 0.12 * depth_scale;
        let w1 = tip - dir * head + perp * wing;
        let w2 = tip - dir * head - perp * wing;
        let head_d = min(seg_dist(p, tip, w1), seg_dist(p, tip, w2));
        let head_m = (1.0 - smoothstep(0.022 * depth_scale, 0.048 * depth_scale, head_d)) * sphere_mask;
        col = mix(col, u.accent.rgb, head_m * arrow_a);
        alpha = max(alpha, head_m * 0.98);

        // Glowing wind-origin handle pin.
        let pin_d = length(p - pin);
        let pin_halo = (1.0 - smoothstep(0.06, 0.19, pin_d)) * sphere_mask;
        let pin_core = (1.0 - smoothstep(0.075, 0.115, pin_d)) * sphere_mask;
        col = mix(col, u.accent.rgb, pin_halo * 0.35);
        col = mix(col, vec3f(1.0, 0.97, 0.92), pin_core * 0.85);
        alpha = max(alpha, pin_core);
    } else {
        // Calm center ring.
        let calm_ring = (1.0 - smoothstep(0.014, 0.036, abs(r - 0.18))) * sphere_mask;
        col = mix(col, u.muted.rgb, calm_ring * 0.55);
    }

    let encoded = encode_col(col);
    return vec4f(encoded * alpha, alpha);
}
"#;

impl shader::Pipeline for WindCompassPipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Trogdor 3D Wind Compass"),
            source: wgpu::ShaderSource::Wgsl(WIND_COMPASS_WGSL.into()),
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Wind compass uniform"),
            size: std::mem::size_of::<WindCompassUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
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
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("3D Wind Compass SDF"),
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
            uniform,
            bind,
            is_srgb: format.is_srgb(),
        }
    }
}

fn wind_compass_uniform(
    wind: Wind3D,
    accent: Color,
    muted: Color,
    surface: Color,
    is_srgb: bool,
) -> WindCompassUniform {
    let w = wind.sanitized();
    let (wx, wy, wz) = w.flow_vector();
    let [ar, ag, ab, _] = accent.into_linear();
    let [mr, mg, mb, _] = muted.into_linear();
    let [sr, sg, sb, _] = surface.into_linear();
    WindCompassUniform {
        accent: [ar, ag, ab, 1.0],
        muted: [mr, mg, mb, 1.0],
        surface: [sr, sg, sb, 1.0],
        wind_az_el_str_act: [
            w.azimuth_deg.to_radians(),
            w.elevation_deg.to_radians(),
            w.strength,
            if w.is_active() { 1.0 } else { 0.0 },
        ],
        flow_xyz_srgb: [wx, wy, wz, if is_srgb { 1.0 } else { 0.0 }],
    }
}

impl shader::Primitive for WindCompassPrimitive {
    type Pipeline = WindCompassPipeline;

    fn prepare(
        &self,
        pipeline: &mut WindCompassPipeline,
        _device: &wgpu::Device,
        queue: &wgpu::Queue,
        _bounds: &Rectangle,
        _viewport: &shader::Viewport,
    ) {
        let u = wind_compass_uniform(
            self.wind,
            self.accent,
            self.muted,
            self.surface,
            pipeline.is_srgb,
        );
        queue.write_buffer(&pipeline.uniform, 0, bytemuck::bytes_of(&u));
    }

    fn draw(&self, pipeline: &WindCompassPipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        pass.set_pipeline(&pipeline.pipeline);
        pass.set_bind_group(0, &pipeline.bind, &[]);
        pass.draw(0..3, 0..1);
        true
    }
}

/// Interactive 3D spherical wind-direction compass orb.
/// Click & drag anywhere on the orb to aim azimuth + depth (`Behind` = blowing toward you,
/// `Front` = blowing away, `Left`/`Right` = crosswind) and breeze strength (distance from center);
/// scroll over the orb to tilt 3D vertical pitch (`-45°..+45°`).
pub struct WindCompass<F> {
    pub wind: Wind3D,
    pub accent: Color,
    pub muted: Color,
    pub surface: Color,
    pub on_change: F,
}

impl<F> WindCompass<F> {
    fn wind_from_point(&self, pos: Point, bounds: Rectangle) -> Wind3D {
        let cx = bounds.width * 0.5;
        let cy = bounds.height * 0.5;
        let r = (bounds.width.min(bounds.height) * 0.42).max(1.0);
        let dx = (pos.x - cx) / r;
        let dy = (pos.y - cy) / r;
        let dist = dx.hypot(dy).clamp(0.0, 1.0);
        let cur = self.wind.sanitized();
        if dist < 0.14 {
            Wind3D::from_direction(cur.azimuth_deg, cur.elevation_deg, 0.0)
        } else {
            let az = dx.atan2(-dy).to_degrees().rem_euclid(360.0);
            let strength = ((dist - 0.14) / 0.86).clamp(0.16, 1.0);
            Wind3D::from_direction(az, cur.elevation_deg, strength)
        }
    }
}

impl<Message, F> shader::Program<Message> for WindCompass<F>
where
    F: Fn(Wind3D) -> Message,
{
    type State = WindCompassState;
    type Primitive = WindCompassPrimitive;

    fn update(
        &self,
        state: &mut Self::State,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<shader::Action<Message>> {
        match event {
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position_in(bounds) {
                    state.dragging = true;
                    let next = self.wind_from_point(pos, bounds);
                    return Some(shader::Action::publish((self.on_change)(next)).and_capture());
                }
            }
            iced::Event::Mouse(mouse::Event::CursorMoved { .. }) if state.dragging => {
                if let Some(pos) = cursor.position_from(bounds.position()) {
                    let next = self.wind_from_point(pos, bounds);
                    return Some(shader::Action::publish((self.on_change)(next)).and_capture());
                }
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | iced::Event::Window(iced::window::Event::Unfocused) => {
                if state.dragging {
                    state.dragging = false;
                    return Some(shader::Action::request_redraw());
                }
            }
            iced::Event::Mouse(mouse::Event::WheelScrolled { delta })
                if cursor.position_in(bounds).is_some() =>
            {
                let dy = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y,
                    mouse::ScrollDelta::Pixels { y, .. } => *y / 24.0,
                };
                if dy.abs() > 0.01 {
                    let cur = self.wind.sanitized();
                    let step = if dy > 0.0 { 5.0 } else { -5.0 };
                    let next_strength = if cur.strength < 0.01 {
                        0.42
                    } else {
                        cur.strength
                    };
                    let next = Wind3D::from_direction(
                        cur.azimuth_deg,
                        (cur.elevation_deg + step).clamp(-45.0, 45.0),
                        next_strength,
                    );
                    return Some(shader::Action::publish((self.on_change)(next)).and_capture());
                }
            }
            _ => {}
        }
        None
    }

    fn draw(
        &self,
        _state: &Self::State,
        _cursor: mouse::Cursor,
        _bounds: Rectangle,
    ) -> Self::Primitive {
        WindCompassPrimitive {
            wind: self.wind,
            accent: self.accent,
            muted: self.muted,
            surface: self.surface,
        }
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.dragging {
            mouse::Interaction::Grabbing
        } else if cursor.position_in(bounds).is_some() {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }
}

pub fn wind_compass<'a, Message: 'a>(
    wind: Wind3D,
    accent: Color,
    muted: Color,
    _line: Color,
    surface: Color,
    size: f32,
    on_change: impl Fn(Wind3D) -> Message + 'a,
) -> Element<'a, Message> {
    shader(WindCompass {
        wind,
        accent,
        muted,
        surface,
        on_change,
    })
    .width(Length::Fixed(size))
    .height(Length::Fixed(size))
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burn_uniform_layout_sanitization_and_zero_bounds_skip() {
        assert_eq!(std::mem::size_of::<BurnUniform>(), 64);
        assert_eq!(std::mem::size_of::<BurnUniform>() % 16, 0);
        let hostile = Flame::hearth(f32::INFINITY, f32::NAN, DesktopTheme::Paper, false)
            .with_wind(Wind3D::from_direction(f32::NAN, f32::INFINITY, f32::NAN));
        let u = hostile.uniform(
            Rectangle::new(iced::Point::ORIGIN, iced::Size::new(0.0, -5.0)),
            f32::NAN,
            true,
        );
        assert_eq!(u.time, 0.0);
        assert_eq!(u.intensity, 0.0);
        assert_eq!(u.width, 1.0);
        assert_eq!(u.height, 1.0);
        assert_eq!(u.theme_mode, 2.0);
        assert_eq!(u.is_srgb, 1.0);
        assert_eq!(u.scale_factor, 1.0);
        assert_eq!(u.full_stage, 0.0);
        assert_eq!(u.wind_x, 0.0);
        assert_eq!(u.wind_y, 0.0);
        assert_eq!(u.wind_z, 0.0);
        assert_eq!(u.fullscreen_mode, 0.0);
        assert_eq!(u.streak_tier, 0.0);
        assert_eq!(u._pad0, 0.0);
        assert_eq!(u._pad1, 0.0);
        assert_eq!(u._pad2, 0.0);
        assert!(!hostile.should_draw(Rectangle::new(
            iced::Point::ORIGIN,
            iced::Size::new(100.0, 50.0),
        )));

        let active = Flame::fullscreen_hearth(6005.5, 1.5, DesktopTheme::Midnight, true)
            .with_wind(Wind3D::from_direction(270.0, 0.0, 0.5))
            .with_streak_tier(3);
        let u2 = active.uniform(
            Rectangle::new(iced::Point::ORIGIN, iced::Size::new(1920.0, 1080.0)),
            2.0,
            false,
        );
        assert!((u2.time - (6005.5 * HEARTH_TIME_SCALE).rem_euclid(6000.0)).abs() < 1e-3);
        assert_eq!(u2.intensity, 1.0);
        assert_eq!(u2.width, 3840.0);
        assert_eq!(u2.height, 2160.0);
        assert_eq!(u2.theme_mode, 1.0);
        assert_eq!(u2.scale_factor, 2.0);
        assert_eq!(u2.full_stage, 1.0);
        assert_eq!(u2.fullscreen_mode, 1.0);
        assert_eq!(u2.streak_tier, 3.0);
        assert!((u2.wind_x - 0.5).abs() < 1e-4);
        assert!(active.should_draw(Rectangle::new(
            iced::Point::ORIGIN,
            iced::Size::new(116.0, 52.0),
        )));
        assert!(!active.should_draw(Rectangle::new(
            iced::Point::ORIGIN,
            iced::Size::new(0.0, 52.0),
        )));
    }

    #[test]
    fn streak_tier_defaults_clamping_sanitization_and_frozen_determinism() {
        let bounds = Rectangle::new(Point::ORIGIN, iced::Size::new(360.0, 122.0));
        // All existing constructors default to streak_tier = 0.
        assert_eq!(
            Flame::hearth(1.0, 0.6, DesktopTheme::Graphite, false).streak_tier,
            0
        );
        assert_eq!(
            Flame::fullscreen_hearth(1.0, 0.6, DesktopTheme::Midnight, true).streak_tier,
            0
        );
        assert_eq!(
            Flame::settings_hearth(1.0, 0.6, DesktopTheme::Paper, false).streak_tier,
            0
        );

        // Builder accepts 0..=3 and clamps hostile out-of-range values to 3.
        for tier in 0u8..=3 {
            let f = Flame::hearth(4.2, 0.75, DesktopTheme::DreSynth, true).with_streak_tier(tier);
            assert_eq!(f.streak_tier, tier);
            assert_eq!(f.uniform(bounds, 2.0, true).streak_tier, f32::from(tier));
        }
        let clamped = Flame::hearth(4.2, 0.75, DesktopTheme::Pedurple, true).with_streak_tier(255);
        assert_eq!(clamped.streak_tier, 3);
        assert_eq!(clamped.uniform(bounds, 2.0, true).streak_tier, 3.0);

        // Direct mutation of public field above 3 still sanitizes safely at uniform boundary.
        let mut mutated = Flame::hearth(4.2, 0.75, DesktopTheme::Graphite, true);
        mutated.streak_tier = 99;
        assert_eq!(mutated.uniform(bounds, 1.0, true).streak_tier, 3.0);

        // Frozen capture frames produce bit-identical uniforms for identical (time, intensity, tier).
        let u_a = clamped.uniform(bounds, 2.0, true);
        let u_b = clamped.uniform(bounds, 2.0, true);
        assert_eq!(bytemuck::bytes_of(&u_a), bytemuck::bytes_of(&u_b));
    }

    #[tokio::test]
    async fn flame_wgsl_compiles_with_pipeline() {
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
        let _pipeline = <Pipeline as shader::Pipeline>::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
        );
        let err = device.pop_error_scope().await;
        assert!(err.is_none(), "flame.wgsl validation failed: {err:?}");
    }

    #[test]
    fn flame_draw_maps_live_cursor_and_tracks_click_hold_blowing() {
        let bounds = Rectangle::new(iced::Point::ORIGIN, iced::Size::new(320.0, 122.0));
        let live = Flame::hearth(2.0, 0.8, DesktopTheme::Graphite, false);
        let over_kpi = mouse::Cursor::Available(iced::Point::new(60.0, 61.0));
        let over_fire = mouse::Cursor::Available(iced::Point::new(260.0, 61.0));
        let mut state = PointerState::default();

        // Hovering over KPI half is ignored; clicking over KPI half does not trigger blowing.
        assert_eq!(
            <Flame as shader::Program<()>>::draw(&live, &state, over_kpi, bounds).cursor_uv,
            None
        );
        let press = iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        let release = iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
        assert!(
            <Flame as shader::Program<()>>::update(&live, &mut state, &press, bounds, over_kpi)
                .is_none()
        );
        assert!(!state.blowing);

        // Hovering over fire maps cursor without blowing; pressing left button enables blowing.
        let hovered = <Flame as shader::Program<()>>::draw(&live, &state, over_fire, bounds);
        assert!(hovered.cursor_uv.is_some());
        assert!(!hovered.blowing);

        assert!(
            <Flame as shader::Program<()>>::update(&live, &mut state, &press, bounds, over_fire)
                .is_some()
        );
        assert!(state.blowing);
        let blown = <Flame as shader::Program<()>>::draw(&live, &state, over_fire, bounds);
        assert!(blown.blowing);

        // Dragging while held continues blowing at the new live cursor position.
        let moved_fire = mouse::Cursor::Available(iced::Point::new(220.0, 48.0));
        let dragged = <Flame as shader::Program<()>>::draw(&live, &state, moved_fire, bounds);
        assert!(dragged.blowing);
        assert_ne!(dragged.cursor_uv, blown.cursor_uv);

        // Releasing left button anywhere (even outside bounds) stops blowing cleanly.
        let _ =
            <Flame as shader::Program<()>>::update(&live, &mut state, &release, bounds, over_kpi);
        assert!(!state.blowing);

        // Frozen frames never map cursor or blow.
        let frozen = Flame::hearth(2.0, 0.8, DesktopTheme::Graphite, true);
        let frozen_draw = <Flame as shader::Program<()>>::draw(&frozen, &state, over_fire, bounds);
        assert_eq!(frozen_draw.cursor_uv, None);
        assert!(!frozen_draw.blowing);
    }

    #[test]
    fn fullscreen_hearth_maps_full_viewport_and_wind_compass_sets_3d_orientation() {
        // Fullscreen flame maps even the far-left half (no KPI clear zone) and supports click-hold blowing.
        let fs_bounds = Rectangle::new(iced::Point::ORIGIN, iced::Size::new(1920.0, 1080.0));
        let fs = Flame::fullscreen_hearth(3.5, 0.9, DesktopTheme::DreSynth, false)
            .with_wind(Wind3D::from_direction(0.0, 15.0, 0.5));
        let left_cursor = mouse::Cursor::Available(Point::new(180.0, 540.0));
        let mut state = PointerState::default();
        let press = iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        assert!(
            <Flame as shader::Program<()>>::update(&fs, &mut state, &press, fs_bounds, left_cursor)
                .is_some()
        );
        let drawn = <Flame as shader::Program<()>>::draw(&fs, &state, left_cursor, fs_bounds);
        assert!(drawn.blowing);
        assert!(drawn.cursor_uv.is_some());
        let (u, v, w) = drawn.cursor_uv.unwrap();
        assert!(u < 0.15 && (v - 0.5).abs() < 1e-3 && w == 1.0);

        // WindCompass maps clicks on the 3D globe directly to 3D azimuth + strength + calm deadzone.
        let compass_bounds = Rectangle::new(Point::ORIGIN, iced::Size::new(80.0, 80.0));
        let compass = WindCompass {
            wind: Wind3D::CALM,
            accent: Color::WHITE,
            muted: Color::WHITE,
            surface: Color::BLACK,
            on_change: |w: Wind3D| w,
        };
        // Center click -> Calm.
        let center_w = compass.wind_from_point(Point::new(40.0, 40.0), compass_bounds);
        assert!(!center_w.is_active());
        // Top rim click -> From Behind (0°) blowing toward viewer (+z).
        let top_w = compass.wind_from_point(Point::new(40.0, 10.0), compass_bounds);
        assert!(top_w.is_active());
        assert!(top_w.flow_vector().2 > 0.5);
        // Left rim click -> From Left (270°) blowing right (+x).
        let left_w = compass.wind_from_point(Point::new(10.0, 40.0), compass_bounds);
        assert!(left_w.flow_vector().0 > 0.5);
    }

    #[test]
    fn fixed_timestep_accumulator_eliminates_high_hz_hover_oversampling_and_clamps_stalls() {
        // 240 Hz display (dt = 1/240s) over 240 frames (1.0s) advances exactly 60 simulation steps!
        let mut accum = 0.0_f32;
        let mut total_240 = 0_u32;
        for _ in 0..240 {
            let (steps, rem) = advance_fixed_timestep(accum, 1.0 / 240.0, FIXED_DT, 2);
            assert!(steps <= 1);
            total_240 += steps;
            accum = rem;
        }
        assert!(
            (59..=60).contains(&total_240),
            "expected ~60 steps at 240 Hz, got {total_240}"
        );

        // 120 Hz display (dt = 1/120s) over 120 frames (1.0s) advances ~60 simulation steps!
        accum = 0.0;
        let mut total_120 = 0_u32;
        for _ in 0..120 {
            let (steps, rem) = advance_fixed_timestep(accum, 1.0 / 120.0, FIXED_DT, 2);
            assert!(steps <= 1);
            total_120 += steps;
            accum = rem;
        }
        assert!(
            (59..=60).contains(&total_120),
            "expected ~60 steps at 120 Hz, got {total_120}"
        );

        // Rapid 2.5ms mouse-hover redraws do not step until accumulated >= 1/60s.
        let (s1, r1) = advance_fixed_timestep(0.0, 0.0025, FIXED_DT, 2);
        assert_eq!(s1, 0);
        assert!((r1 - 0.0025).abs() < 1e-6);

        // 5-second background stall clamps cleanly to max_steps = 2 (zero spiral-of-death)
        // and Hostile NaN/Inf/negative inputs never panic or spin.
        let (stalled, rem_stall) = advance_fixed_timestep(0.0, 5.0, FIXED_DT, 2);
        assert_eq!(stalled, 2);
        assert!(rem_stall < FIXED_DT);
        assert_eq!(
            advance_fixed_timestep(f32::NAN, f32::INFINITY, FIXED_DT, 2),
            (0, 0.0)
        );
        assert_eq!(advance_fixed_timestep(0.005, -1.0, FIXED_DT, 2).0, 0);
    }

    #[test]
    fn wind_compass_uniform_converts_srgb_colors_to_linear_space() {
        let srgb_mid = Color::from_rgb(0.5, 0.5, 0.5);
        let expected_lin = srgb_mid.into_linear();
        let u = wind_compass_uniform(Wind3D::CALM, srgb_mid, srgb_mid, srgb_mid, true);
        assert!((u.accent[0] - expected_lin[0]).abs() < 1e-6);
        assert!(u.accent[0] < 0.25, "0.5 sRGB must convert to ~0.214 linear");
        assert!((u.muted[1] - expected_lin[1]).abs() < 1e-6);
        assert!((u.surface[2] - expected_lin[2]).abs() < 1e-6);
    }

    #[tokio::test]
    async fn flame_pipeline_isolates_uniform_slots_across_multiple_widgets_in_one_frame() {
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
        let mut pipeline = <Pipeline as shader::Pipeline>::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
        );
        pipeline.ensure_fullscreen_sim(&device, &queue);
        let slot_a = pipeline.alloc_slot(&device, false);
        let slot_b = pipeline.alloc_slot(&device, true);
        assert_ne!(slot_a, slot_b);
        assert!(!pipeline.slots[slot_a].is_fs);
        assert!(pipeline.slots[slot_b].is_fs);
        assert!(pipeline.slots[slot_b].binds_fs.is_some());
    }
}
