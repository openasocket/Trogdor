//! Real-time 2D GPU Navier-Stokes + Vorticity Confinement + MacCormack + Planckian Blackbody
//! hearth fire renderer (`wgpu` compute + premultiplied alpha fragment composite).
use super::fluid::{
    CaptureStick, FluidSim, SimConfig, StepInput, StickTracker, capture_stick_input,
    cursor_to_sim_uv,
};
use iced::{Rectangle, mouse, wgpu, widget::shader};
use trogdor::model::DesktopTheme;

const FIXED_DT: f32 = 1.0 / 60.0;
/// Slows hearth simulation clock so tongues roll lazily like a real campfire/hearth.
const HEARTH_TIME_SCALE: f32 = 0.56;
const HEARTH_SIM_DT: f32 = FIXED_DT * HEARTH_TIME_SCALE;
const WARMUP_STEPS: u32 = 84;
const LIVE_WARMUP_STEPS: u32 = 56;
const SURFACE_USAGE_HEARTH: u64 = 0;
const SURFACE_SETTINGS_STRIP: u64 = 1;

#[derive(Debug, Default)]
pub struct PointerState {
    blowing: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct Flame {
    pub time: f32,
    pub intensity: f32,
    pub theme: DesktopTheme,
    /// When true (Settings preview strip), fills the entire widget width instead of reserving
    /// the left 50% KPI clear zone on wide Usage cards.
    pub full_stage: bool,
    /// When true (headless capture or reduced-motion static frame), runs a deterministic
    /// fixed-dt warmup latched by `(time, intensity, capture_stick)` instead of continuous stepping.
    pub frozen: bool,
    /// Distinct surface ID so switching Usage <-> Settings resets pointer stick history cleanly.
    pub surface_id: u64,
    /// Mapped cursor position in sim UV `[0..1]x[0..1]` + entry feather weight, populated in `draw()`.
    pub cursor_uv: Option<(f32, f32, f32)>,
    /// True while the user is clicking & holding left mouse over the flames ("blowing on the fire").
    pub blowing: bool,
    /// Optional deterministic capture-only stick fixture (`--capture-stick`).
    pub capture_stick: Option<CaptureStick>,
}

impl Flame {
    pub fn hearth(time: f32, intensity: f32, theme: DesktopTheme, frozen: bool) -> Self {
        Self {
            time,
            intensity,
            theme,
            full_stage: false,
            frozen,
            surface_id: SURFACE_USAGE_HEARTH,
            cursor_uv: None,
            blowing: false,
            capture_stick: None,
        }
    }

    pub fn settings_hearth(time: f32, intensity: f32, theme: DesktopTheme, frozen: bool) -> Self {
        Self {
            time,
            intensity,
            theme,
            full_stage: false,
            frozen,
            surface_id: SURFACE_SETTINGS_STRIP,
            cursor_uv: None,
            blowing: false,
            capture_stick: None,
        }
    }

    pub fn with_capture_stick(mut self, stick: Option<CaptureStick>) -> Self {
        self.capture_stick = stick;
        self
    }

    #[cfg(test)]
    pub fn preview(time: f32, intensity: f32, theme: DesktopTheme, frozen: bool) -> Self {
        Self {
            time,
            intensity,
            theme,
            full_stage: true,
            frozen,
            surface_id: SURFACE_SETTINGS_STRIP,
            cursor_uv: None,
            blowing: false,
            capture_stick: None,
        }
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
        BurnUniform {
            time: sanitize_time(self.time * HEARTH_TIME_SCALE),
            intensity: sanitize_intensity(self.intensity),
            width: phys_w,
            height: phys_h,
            theme_mode: theme_mode(self.theme),
            is_srgb: if is_srgb { 1.0 } else { 0.0 },
            scale_factor: scale,
            full_stage: if self.full_stage { 1.0 } else { 0.0 },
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

impl<Message> shader::Program<Message> for Flame {
    type State = PointerState;
    type Primitive = Self;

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

    fn draw(&self, state: &Self::State, cursor: mouse::Cursor, bounds: Rectangle) -> Self {
        let mut out = *self;
        out.cursor_uv = self.map_live_cursor(cursor, bounds);
        out.blowing = !self.frozen && state.blowing && out.cursor_uv.is_some();
        out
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

pub struct Pipeline {
    sim: FluidSim,
    render_pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    binds: [wgpu::BindGroup; 2],
    is_srgb: bool,
    draw_active: bool,
    warmed: bool,
    last_time: Option<f32>,
    frozen_latch: Option<(u32, u32, Option<CaptureStick>)>,
    stick: StickTracker,
    blow_env: f32,
    last_blow_uv: Option<(f32, f32, f32)>,
}

impl shader::Pipeline for Pipeline {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let mut sim = FluidSim::new(device, SimConfig::HEARTH, "Trogdor Hearth FluidSim");
        sim.clear(device, queue);

        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Trogdor Planckian Hearth Fire"),
            source: wgpu::ShaderSource::Wgsl(include_str!("flame.wgsl").into()),
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Burn state"),
            size: std::mem::size_of::<BurnUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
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
        let views = sim.scalar_views();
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
                        resource: wgpu::BindingResource::TextureView(views[i]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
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
            render_pipeline,
            uniform,
            binds,
            is_srgb: format.is_srgb(),
            draw_active: false,
            warmed: false,
            last_time: None,
            frozen_latch: None,
            stick: StickTracker::default(),
            blow_env: 0.0,
            last_blow_uv: None,
        }
    }
}

impl shader::Primitive for Flame {
    type Pipeline = Pipeline;
    fn prepare(
        &self,
        pipeline: &mut Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &shader::Viewport,
    ) {
        pipeline.draw_active = self.should_draw(*bounds);
        if !pipeline.draw_active {
            pipeline.stick.reset();
            pipeline.blow_env = 0.0;
            pipeline.last_blow_uv = None;
            if pipeline.warmed {
                pipeline.sim.clear(device, queue);
                pipeline.warmed = false;
                pipeline.last_time = None;
                pipeline.frozen_latch = None;
            }
            return;
        }

        let u = self.uniform(*bounds, viewport.scale_factor(), pipeline.is_srgb);

        if self.frozen {
            // Deterministic headless-capture / reduced-motion pre-warm latched by (time, intensity, capture_stick).
            pipeline.stick.reset();
            pipeline.blow_env = 0.0;
            pipeline.last_blow_uv = None;
            let key = (u.time.to_bits(), u.intensity.to_bits(), self.capture_stick);
            if pipeline.frozen_latch != Some(key) {
                pipeline.sim.clear(device, queue);
                let start_t = (u.time - WARMUP_STEPS as f32 * HEARTH_SIM_DT).max(0.0);
                for k in 0..WARMUP_STEPS {
                    let st = start_t + (k as f32 + 1.0) * HEARTH_SIM_DT;
                    let stick = self
                        .capture_stick
                        .map(|mode| {
                            capture_stick_input(
                                mode,
                                false,
                                k,
                                WARMUP_STEPS,
                                HEARTH_SIM_DT,
                                pipeline.sim.config,
                            )
                        })
                        .unwrap_or_default();
                    pipeline.sim.step(
                        device,
                        queue,
                        StepInput::hearth_with_stick(HEARTH_SIM_DT, st, u.intensity, stick),
                    );
                }
                pipeline.frozen_latch = Some(key);
                pipeline.warmed = true;
                pipeline.last_time = Some(u.time);
            }
        } else {
            pipeline.frozen_latch = None;
            let bounds_px = (
                bounds.width.clamp(0.0, 16384.0).round() as u32,
                bounds.height.clamp(0.0, 16384.0).round() as u32,
            );
            pipeline.stick.sync_surface(self.surface_id, bounds_px);
            let stick_radius = if self.surface_id == SURFACE_SETTINGS_STRIP {
                0.074
            } else {
                0.064
            };
            let blow_radius = if self.surface_id == SURFACE_SETTINGS_STRIP {
                0.175
            } else {
                0.155
            };
            if self.blowing && self.cursor_uv.is_some() {
                pipeline.last_blow_uv = self.cursor_uv;
            }
            let effective_cursor = if self.cursor_uv.is_some() {
                self.cursor_uv
            } else if pipeline.blow_env > 0.01 {
                pipeline.last_blow_uv
            } else {
                pipeline.stick.reset();
                None
            };
            if !pipeline.warmed {
                // First active live frame: pre-warm so slower hearth flames appear fully developed immediately!
                let start_t = (u.time - LIVE_WARMUP_STEPS as f32 * HEARTH_SIM_DT).max(0.0);
                for k in 0..LIVE_WARMUP_STEPS {
                    let st = start_t + (k as f32 + 1.0) * HEARTH_SIM_DT;
                    pipeline.sim.step(
                        device,
                        queue,
                        StepInput::hearth(HEARTH_SIM_DT, st, u.intensity),
                    );
                }
                pipeline.warmed = true;
                pipeline.last_time = Some(u.time);
                pipeline.stick.commit(effective_cursor);
            } else {
                // Step only when simulation time actually advances (capped at 2 substeps — INV-FIRE-02).
                let prev = pipeline.last_time.unwrap_or(u.time);
                let raw_sim_dt = if u.time >= prev {
                    u.time - prev
                } else {
                    HEARTH_SIM_DT
                };
                if raw_sim_dt > 0.0012 {
                    let wall_dt = (raw_sim_dt / HEARTH_TIME_SCALE).clamp(0.002, 0.25);
                    if self.blowing && self.cursor_uv.is_some() {
                        pipeline.blow_env = (pipeline.blow_env + wall_dt / 0.055).min(1.0);
                    } else {
                        pipeline.blow_env = (pipeline.blow_env - wall_dt / 0.16).max(0.0);
                        if pipeline.blow_env <= 0.001 {
                            pipeline.last_blow_uv = None;
                        }
                    }
                    let steps = if wall_dt > 0.24 {
                        1
                    } else {
                        ((raw_sim_dt / HEARTH_SIM_DT).round() as u32).clamp(1, 2)
                    };
                    let seg = pipeline.stick.begin_frame(effective_cursor, wall_dt);
                    let blow_w = pipeline.blow_env;
                    for k in 0..steps {
                        let st = prev + (k as f32 + 1.0) * HEARTH_SIM_DT;
                        let mut stick = StickTracker::substep_input(
                            seg,
                            k,
                            steps,
                            HEARTH_SIM_DT,
                            pipeline.sim.config,
                            stick_radius,
                        );
                        if blow_w > 0.001 {
                            stick.blow = blow_w * stick.active.clamp(0.25, 1.0);
                            stick.blow_radius = blow_radius;
                        }
                        pipeline.sim.step(
                            device,
                            queue,
                            StepInput::hearth_with_stick(HEARTH_SIM_DT, st, u.intensity, stick),
                        );
                    }
                    pipeline.stick.commit(effective_cursor);
                    pipeline.last_time = Some(u.time);
                }
            }
        }

        queue.write_buffer(&pipeline.uniform, 0, bytemuck::bytes_of(&u));
    }

    fn draw(&self, pipeline: &Pipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        if !pipeline.draw_active {
            return false;
        }
        pass.set_pipeline(&pipeline.render_pipeline);
        pass.set_bind_group(0, &pipeline.binds[pipeline.sim.scalar_index()], &[]);
        pass.draw(0..3, 0..1);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burn_uniform_layout_sanitization_and_zero_bounds_skip() {
        assert_eq!(std::mem::size_of::<BurnUniform>(), 32);
        let hostile = Flame::hearth(f32::INFINITY, f32::NAN, DesktopTheme::Paper, false);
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
        assert!(!hostile.should_draw(Rectangle::new(
            iced::Point::ORIGIN,
            iced::Size::new(100.0, 50.0),
        )));

        let active = Flame::preview(6005.5, 1.5, DesktopTheme::Midnight, true);
        let u2 = active.uniform(
            Rectangle::new(iced::Point::ORIGIN, iced::Size::new(280.0, 114.0)),
            2.0,
            false,
        );
        assert!((u2.time - (6005.5 * HEARTH_TIME_SCALE).rem_euclid(6000.0)).abs() < 1e-3);
        assert_eq!(u2.intensity, 1.0);
        assert_eq!(u2.width, 560.0);
        assert_eq!(u2.height, 228.0);
        assert_eq!(u2.theme_mode, 1.0);
        assert_eq!(u2.scale_factor, 2.0);
        assert_eq!(u2.full_stage, 1.0);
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
}
