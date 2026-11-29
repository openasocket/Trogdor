//! Real-time 2D GPU Navier-Stokes + Vorticity Confinement + MacCormack + Planckian Blackbody
//! hearth fire renderer (`wgpu` compute + premultiplied alpha fragment composite).
use super::fluid::{FluidSim, SimConfig, StepInput};
use iced::{Rectangle, mouse, wgpu, widget::shader};
use trogdor::model::DesktopTheme;

const FIXED_DT: f32 = 1.0 / 60.0;
const WARMUP_STEPS: u32 = 56;

#[derive(Debug, Clone, Copy)]
pub struct Flame {
    pub time: f32,
    pub intensity: f32,
    pub theme: DesktopTheme,
    /// When true (Settings preview strip), fills the entire widget width instead of reserving
    /// the left 50% KPI clear zone on wide Usage cards.
    pub full_stage: bool,
    /// When true (headless capture or reduced-motion static frame), runs a deterministic
    /// fixed-dt warmup latched by `(time, intensity)` instead of continuous live stepping.
    pub frozen: bool,
}

impl Flame {
    pub fn hearth(time: f32, intensity: f32, theme: DesktopTheme, frozen: bool) -> Self {
        Self {
            time,
            intensity,
            theme,
            full_stage: false,
            frozen,
        }
    }

    #[cfg(test)]
    pub fn preview(time: f32, intensity: f32, theme: DesktopTheme, frozen: bool) -> Self {
        Self {
            time,
            intensity,
            theme,
            full_stage: true,
            frozen,
        }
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
            time: sanitize_time(self.time),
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
    type State = ();
    type Primitive = Self;
    fn draw(&self, _: &(), _: mouse::Cursor, _: Rectangle) -> Self {
        *self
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
    frozen_latch: Option<(u32, u32)>,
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
            // Deterministic headless-capture / reduced-motion pre-warm latched by (time, intensity).
            let key = (u.time.to_bits(), u.intensity.to_bits());
            if pipeline.frozen_latch != Some(key) {
                pipeline.sim.clear(device, queue);
                let start_t = (u.time - WARMUP_STEPS as f32 * FIXED_DT).max(0.0);
                for k in 0..WARMUP_STEPS {
                    let st = start_t + (k as f32 + 1.0) * FIXED_DT;
                    pipeline
                        .sim
                        .step(device, queue, StepInput::hearth(FIXED_DT, st, u.intensity));
                }
                pipeline.frozen_latch = Some(key);
                pipeline.warmed = true;
                pipeline.last_time = Some(u.time);
            }
        } else {
            pipeline.frozen_latch = None;
            if !pipeline.warmed {
                // First active live frame: pre-warm so flames appear fully developed immediately!
                let start_t = (u.time - 36.0 * FIXED_DT).max(0.0);
                for k in 0..36 {
                    let st = start_t + (k as f32 + 1.0) * FIXED_DT;
                    pipeline
                        .sim
                        .step(device, queue, StepInput::hearth(FIXED_DT, st, u.intensity));
                }
                pipeline.warmed = true;
                pipeline.last_time = Some(u.time);
            } else {
                // Step only when simulation time actually advances (capped at 2 substeps — INV-FIRE-02).
                let prev = pipeline.last_time.unwrap_or(u.time);
                let raw_dt = if u.time >= prev {
                    u.time - prev
                } else {
                    FIXED_DT
                };
                if raw_dt > 0.002 {
                    let steps = if raw_dt > 0.25 {
                        1
                    } else {
                        ((raw_dt / FIXED_DT).round() as u32).clamp(1, 2)
                    };
                    for k in 0..steps {
                        let st = prev + (k as f32 + 1.0) * FIXED_DT;
                        pipeline.sim.step(
                            device,
                            queue,
                            StepInput::hearth(FIXED_DT, st, u.intensity),
                        );
                    }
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
        assert!((u2.time - 5.5).abs() < 1e-4);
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
}
