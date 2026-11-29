//! Photorealistic 3D volumetric raymarched WGSL fire renderer with premultiplied alpha,
//! physical Retina resolution, and per-theme fire color calibration.
use iced::{Rectangle, mouse, wgpu, widget::shader};
use trogdor::model::DesktopTheme;

#[derive(Debug, Clone, Copy)]
pub struct Flame {
    pub time: f32,
    pub intensity: f32,
    pub theme: DesktopTheme,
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
    _pad: f32,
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
        t.rem_euclid(600.0)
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
            _pad: 0.0,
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
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    bind: wgpu::BindGroup,
    is_srgb: bool,
    draw_active: bool,
}

impl shader::Pipeline for Pipeline {
    fn new(device: &wgpu::Device, _: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Trogdor 3D volumetric flame"),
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
            label: Some("Procedural 3D volumetric fire"),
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
            draw_active: false,
        }
    }
}

impl shader::Primitive for Flame {
    type Pipeline = Pipeline;
    fn prepare(
        &self,
        pipeline: &mut Pipeline,
        _: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &shader::Viewport,
    ) {
        pipeline.draw_active = self.should_draw(*bounds);
        if !pipeline.draw_active {
            return;
        }
        let u = self.uniform(*bounds, viewport.scale_factor(), pipeline.is_srgb);
        queue.write_buffer(&pipeline.uniform, 0, bytemuck::bytes_of(&u));
    }
    fn draw(&self, pipeline: &Pipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        if !pipeline.draw_active {
            return false;
        }
        pass.set_pipeline(&pipeline.pipeline);
        pass.set_bind_group(0, &pipeline.bind, &[]);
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
        let hostile = Flame {
            time: f32::INFINITY,
            intensity: f32::NAN,
            theme: DesktopTheme::Paper,
        };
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
        assert!(!hostile.should_draw(Rectangle::new(
            iced::Point::ORIGIN,
            iced::Size::new(100.0, 50.0),
        )));

        let active = Flame {
            time: 1205.5,
            intensity: 1.5,
            theme: DesktopTheme::Midnight,
        };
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
