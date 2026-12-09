//! Zero-dependency GPU-antialiased chart shaders (donut ring + smooth area spline)
//! and sleek native Iced stacked/ranked bar primitives.
use crate::appearance::Colors;
use iced::{
    Alignment, Border, Color, Element, Fill, Length, Rectangle, mouse, wgpu,
    widget::{Space, column, container, row, shader, stack, tooltip},
};
use std::sync::atomic::{AtomicUsize, Ordering};
use trogdor::model::{DesktopTheme, TimeSeriesViz};

const MAX_SHADER_SLOTS: usize = 16;

fn color_vec(c: Color, is_srgb: bool) -> [f32; 4] {
    if is_srgb {
        c.into_linear()
    } else {
        [c.r, c.g, c.b, c.a]
    }
}

fn mix_color(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color::from_rgb(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
    )
}

/// Restrained cohesive 6-slot palette derived from theme tokens (separable even on neutral Grok slate).
pub(crate) fn model_slot_color(slot: usize, c: Colors) -> Color {
    match slot {
        0 => c.accent,
        1 => c.positive,
        2 => mix_color(c.warning, c.accent, 0.35),
        3 => mix_color(c.positive, c.accent, 0.50),
        4 => mix_color(c.ink, c.muted, 0.35),
        _ => c.muted,
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct DonutUniform {
    count: u32,
    is_paper: u32,
    width: f32,
    height: f32,
    bg_color: [f32; 4],
    track_color: [f32; 4],
    colors: [[f32; 4]; 6],
    shares_lo: [f32; 4],
    shares_hi: [f32; 4],
}

#[derive(Debug, Clone)]
pub(crate) struct DonutChart {
    pub segments: Vec<(Color, f32)>,
    pub theme: DesktopTheme,
    pub colors: Colors,
}

impl DonutChart {
    fn uniform(&self, bounds: Rectangle, is_srgb: bool) -> DonutUniform {
        // Stack-allocated normalization with max-scaling so [f32::MAX, f32::MAX] never overflows.
        let mut raw_cols = [Color::TRANSPARENT; 6];
        let mut raw_vals = [0.0f32; 6];
        let mut count = 0usize;
        let mut max_v = 0.0f32;
        for &(col, s) in &self.segments {
            if count >= 6 {
                break;
            }
            if s.is_finite() && s > 0.0 {
                raw_cols[count] = col;
                raw_vals[count] = s;
                max_v = max_v.max(s);
                count += 1;
            }
        }
        let mut colors = [[0.0f32; 4]; 6];
        let mut shares = [0.0f32; 6];
        if count > 0 && max_v > 0.0 {
            let scaled_sum: f64 = raw_vals[..count]
                .iter()
                .map(|&v| f64::from(v) / f64::from(max_v))
                .sum();
            if scaled_sum.is_finite() && scaled_sum > 0.0 {
                for i in 0..count {
                    colors[i] = color_vec(raw_cols[i], is_srgb);
                    let ratio = (f64::from(raw_vals[i]) / f64::from(max_v)) / scaled_sum;
                    shares[i] = if ratio.is_finite() {
                        ratio.clamp(0.0, 1.0) as f32
                    } else {
                        0.0
                    };
                }
            } else {
                count = 0;
            }
        } else {
            count = 0;
        }
        DonutUniform {
            count: count as u32,
            is_paper: u32::from(self.theme == DesktopTheme::Paper),
            width: if bounds.width.is_finite() {
                bounds.width.clamp(1.0, 16384.0)
            } else {
                1.0
            },
            height: if bounds.height.is_finite() {
                bounds.height.clamp(1.0, 16384.0)
            } else {
                1.0
            },
            bg_color: color_vec(self.colors.surface, is_srgb),
            track_color: color_vec(self.colors.line, is_srgb),
            colors,
            shares_lo: [shares[0], shares[1], shares[2], shares[3]],
            shares_hi: [shares[4], shares[5], 0.0, 0.0],
        }
    }
}

#[derive(Debug)]
pub(crate) struct DonutPrimitive {
    chart: DonutChart,
    slot: AtomicUsize,
}

impl<Message> shader::Program<Message> for DonutChart {
    type State = ();
    type Primitive = DonutPrimitive;
    fn draw(&self, _: &(), _: mouse::Cursor, _: Rectangle) -> DonutPrimitive {
        DonutPrimitive {
            chart: self.clone(),
            slot: AtomicUsize::new(usize::MAX),
        }
    }
}

pub(crate) struct DonutPipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    slots: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    next_slot: usize,
    is_srgb: bool,
}

impl DonutPipeline {
    fn alloc_slot(&mut self, device: &wgpu::Device) -> usize {
        let idx = self.next_slot % MAX_SHADER_SLOTS;
        self.next_slot = self.next_slot.wrapping_add(1);
        if idx >= self.slots.len() {
            let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Donut uniform"),
                size: std::mem::size_of::<DonutUniform>() as u64,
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

impl shader::Pipeline for DonutPipeline {
    fn new(device: &wgpu::Device, _: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Trogdor donut chart"),
            source: wgpu::ShaderSource::Wgsl(include_str!("charts.wgsl").into()),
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
            label: Some("Donut chart pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vertex"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fragment_donut"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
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
            slots: Vec::with_capacity(4),
            next_slot: 0,
            is_srgb: format.is_srgb(),
        }
    }
}

impl shader::Primitive for DonutPrimitive {
    type Pipeline = DonutPipeline;
    fn prepare(
        &self,
        pipeline: &mut DonutPipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        _: &shader::Viewport,
    ) {
        let valid = bounds.width.is_finite()
            && bounds.height.is_finite()
            && bounds.width >= 1.0
            && bounds.height >= 1.0;
        if !valid {
            self.slot.store(usize::MAX, Ordering::Release);
            return;
        }
        let idx = pipeline.alloc_slot(device);
        let u = self.chart.uniform(*bounds, pipeline.is_srgb);
        queue.write_buffer(&pipeline.slots[idx].0, 0, bytemuck::bytes_of(&u));
        self.slot.store(idx, Ordering::Release);
    }
    fn draw(&self, pipeline: &DonutPipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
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

/// Theme-calibrated thermal endpoints (cool low-burn, mid-heat, fiery peak) for the burn curve.
fn thermal_palette(theme: DesktopTheme) -> (Color, Color, Color) {
    match theme {
        DesktopTheme::Graphite => (
            Color::from_rgb8(0x46, 0x8F, 0xAE), // cool slate-teal low burn
            Color::from_rgb8(0xF2, 0x8D, 0x3B), // warm amber mid burn
            Color::from_rgb8(0xFF, 0x5A, 0x1F), // fiery orange-ember peak
        ),
        DesktopTheme::Midnight => (
            Color::from_rgb8(0x3E, 0x5B, 0x9C), // cool deep indigo low burn
            Color::from_rgb8(0x5B, 0xA4, 0xFF), // electric sapphire mid burn
            Color::from_rgb8(0x9C, 0xEC, 0xFF), // incandescent cyan-plasma peak
        ),
        DesktopTheme::Paper => (
            Color::from_rgb8(0x2A, 0x6B, 0x86), // cool studio steel-teal low burn
            Color::from_rgb8(0xC8, 0x5C, 0x1E), // rich copper-sienna mid burn
            Color::from_rgb8(0xC9, 0x2E, 0x0E), // vivid vermilion flame peak
        ),
        DesktopTheme::DreSynth => (
            Color::from_rgb8(0x7B, 0x3F, 0xE4), // deep synth violet low burn
            Color::from_rgb8(0xFF, 0x44, 0xEE), // hot neon magenta mid burn
            Color::from_rgb8(0x00, 0xFF, 0xCC), // electric cyber-mint peak
        ),
        DesktopTheme::Pedurple => (
            Color::from_rgb8(0x4F, 0xD1, 0xE0), // cool teal-cyan low burn
            Color::from_rgb8(0x91, 0x46, 0xFF), // royal Twitch purple mid burn
            Color::from_rgb8(0xD0, 0xA6, 0xFF), // luminous lavender-orchid peak
        ),
    }
}

const AREA_SAMPLE_VECS: usize = 360;
const MAX_AREA_SAMPLES: usize = AREA_SAMPLE_VECS * 4;

fn sanitize_convection(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn sanitize_chart_time(t: f32) -> f32 {
    if t.is_finite() {
        t.rem_euclid(6000.0)
    } else {
        0.0
    }
}

/// Maps live tokens-per-minute burn rate to chart thermal convection intensity `[0.0..=1.0]`:
/// - `0..100k` (or `!enabled`, negative, `NaN`, `Inf`) -> `0.0`
/// - `100k..1M` -> smooth Hermite ramp `0.15..1.0`
/// - `>= 1M` (finite) -> `1.0`
#[allow(dead_code)]
pub fn convection_for_burn_rate(tpm: f64, enabled: bool) -> f32 {
    if !enabled || !tpm.is_finite() || tpm < 100_000.0 {
        return 0.0;
    }
    if tpm >= 1_000_000.0 {
        return 1.0;
    }
    let t = ((tpm - 100_000.0) / 900_000.0).clamp(0.0, 1.0);
    let smooth = t * t * (3.0 - 2.0 * t);
    (0.15 + 0.85 * smooth) as f32
}

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct AreaUniform {
    count: u32,
    peak_idx: u32,
    theme_mode: u32,
    has_data: u32,
    width: f32,
    height: f32,
    unobs_count: u32,
    viz_style: u32,
    convection_intensity: f32,
    time: f32,
    _pad0: f32,
    _pad1: f32,
    cool_color: [f32; 4],
    mid_color: [f32; 4],
    hot_color: [f32; 4],
    line_color: [f32; 4],
    samples: [[f32; 4]; AREA_SAMPLE_VECS],
}

#[derive(Debug, Clone)]
pub struct AreaChart {
    pub values: Vec<u64>,
    pub unobs: usize,
    pub style: u32,
    pub theme: DesktopTheme,
    pub colors: Colors,
    pub convection_intensity: f32,
    pub time: f32,
}

impl AreaChart {
    pub fn new(
        values: Vec<u64>,
        unobs: usize,
        style: u32,
        theme: DesktopTheme,
        colors: Colors,
    ) -> Self {
        Self {
            values,
            unobs,
            style,
            theme,
            colors,
            convection_intensity: 0.0,
            time: 0.0,
        }
    }

    #[allow(dead_code)]
    pub fn with_convection(mut self, intensity: f32) -> Self {
        self.convection_intensity = sanitize_convection(intensity);
        self
    }

    #[allow(dead_code)]
    pub fn with_time(mut self, time: f32) -> Self {
        self.time = sanitize_chart_time(time);
        self
    }

    fn uniform(&self, bounds: Rectangle, is_srgb: bool) -> AreaUniform {
        let skipped = self.values.len().saturating_sub(MAX_AREA_SAMPLES);
        let slice: &[u64] = &self.values[skipped..];
        let max_val = slice.iter().copied().max().unwrap_or(0);
        let mut peak_idx = 0usize;
        if max_val > 0 {
            for (i, &v) in slice.iter().enumerate() {
                if v == max_val {
                    peak_idx = i;
                }
            }
        }
        let mut packed = [[0.0f32; 4]; AREA_SAMPLE_VECS];
        if max_val > 0 {
            for (i, &v) in slice.iter().enumerate() {
                packed[i / 4][i % 4] = (v as f64 / max_val as f64).clamp(0.0, 1.0) as f32;
            }
        }
        let (cool, mid, hot) = thermal_palette(self.theme);
        let theme_mode = match self.theme {
            DesktopTheme::Graphite => 0,
            DesktopTheme::Midnight => 1,
            DesktopTheme::Paper => 2,
            DesktopTheme::DreSynth => 3,
            DesktopTheme::Pedurple => 4,
        };
        let count = slice.len().max(1);
        let unobs_count = self.unobs.saturating_sub(skipped).min(count) as u32;
        AreaUniform {
            count: count as u32,
            peak_idx: peak_idx as u32,
            theme_mode,
            has_data: u32::from(max_val > 0),
            width: if bounds.width.is_finite() {
                bounds.width.clamp(1.0, 16384.0)
            } else {
                1.0
            },
            height: if bounds.height.is_finite() {
                bounds.height.clamp(1.0, 16384.0)
            } else {
                1.0
            },
            unobs_count,
            viz_style: self.style,
            convection_intensity: sanitize_convection(self.convection_intensity),
            time: sanitize_chart_time(self.time),
            _pad0: 0.0,
            _pad1: 0.0,
            cool_color: color_vec(cool, is_srgb),
            mid_color: color_vec(mid, is_srgb),
            hot_color: color_vec(hot, is_srgb),
            line_color: color_vec(self.colors.line, is_srgb),
            samples: packed,
        }
    }
}

#[derive(Debug)]
pub struct AreaPrimitive {
    chart: AreaChart,
    slot: AtomicUsize,
}

impl<Message> shader::Program<Message> for AreaChart {
    type State = ();
    type Primitive = AreaPrimitive;
    fn draw(&self, _: &(), _: mouse::Cursor, _: Rectangle) -> AreaPrimitive {
        AreaPrimitive {
            chart: self.clone(),
            slot: AtomicUsize::new(usize::MAX),
        }
    }
}

pub struct AreaPipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    slots: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    next_slot: usize,
    is_srgb: bool,
}

impl AreaPipeline {
    fn alloc_slot(&mut self, device: &wgpu::Device) -> usize {
        let idx = self.next_slot % MAX_SHADER_SLOTS;
        self.next_slot = self.next_slot.wrapping_add(1);
        if idx >= self.slots.len() {
            let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Area uniform"),
                size: std::mem::size_of::<AreaUniform>() as u64,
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

impl shader::Pipeline for AreaPipeline {
    fn new(device: &wgpu::Device, _: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Trogdor area chart"),
            source: wgpu::ShaderSource::Wgsl(include_str!("charts.wgsl").into()),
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
            label: Some("Area chart pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vertex"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fragment_area"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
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
            slots: Vec::with_capacity(4),
            next_slot: 0,
            is_srgb: format.is_srgb(),
        }
    }
}

impl shader::Primitive for AreaPrimitive {
    type Pipeline = AreaPipeline;
    fn prepare(
        &self,
        pipeline: &mut AreaPipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        _: &shader::Viewport,
    ) {
        let valid = bounds.width.is_finite()
            && bounds.height.is_finite()
            && bounds.width >= 1.0
            && bounds.height >= 1.0;
        if !valid {
            self.slot.store(usize::MAX, Ordering::Release);
            return;
        }
        let idx = pipeline.alloc_slot(device);
        let u = self.chart.uniform(*bounds, pipeline.is_srgb);
        queue.write_buffer(&pipeline.slots[idx].0, 0, bytemuck::bytes_of(&u));
        self.slot.store(idx, Ordering::Release);
    }
    fn draw(&self, pipeline: &AreaPipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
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

/// Sleek 100% stacked horizontal bar with dashed empty fallback (no zero-division).
pub(crate) fn stacked_bar<'a, M: 'a>(
    segments: &[(Color, f32)],
    height: f32,
    c: Colors,
) -> Element<'a, M> {
    let clean: Vec<(Color, f32)> = segments
        .iter()
        .copied()
        .filter(|(_, s)| s.is_finite() && *s > 0.0)
        .collect();
    let max_v = clean.iter().map(|(_, s)| *s).fold(0.0f32, f32::max);
    let scaled_sum: f64 = if max_v > 0.0 {
        clean
            .iter()
            .map(|(_, s)| f64::from(*s) / f64::from(max_v))
            .sum()
    } else {
        0.0
    };
    if !scaled_sum.is_finite() || scaled_sum <= 0.0 {
        return dashed_track(height, c);
    }
    let mut bar = row![].spacing(2).height(height);
    for (col, share) in clean {
        let ratio = (f64::from(share) / f64::from(max_v)) / scaled_sum;
        let portion = (ratio * 1000.0).round().clamp(18.0, 1000.0) as u16;
        bar = bar.push(
            container(Space::new().height(height))
                .width(Length::FillPortion(portion))
                .height(height)
                .style(move |_| container::Style {
                    background: Some(col.into()),
                    border: Border {
                        radius: (height * 0.4).into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
        );
    }
    container(bar)
        .width(Fill)
        .height(height)
        .style(move |_| container::Style {
            background: Some(c.raised.into()),
            border: Border {
                radius: (height * 0.45).into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

/// Sleek horizontal proportional bar inside a recessed track; dashed when unknown/stale.
pub(crate) fn rank_bar<'a, M: 'a>(
    ratio: f32,
    fill: Color,
    known: bool,
    height: f32,
    c: Colors,
) -> Element<'a, M> {
    if !known || !ratio.is_finite() {
        return dashed_track(height, c);
    }
    let r = ratio.clamp(0.0, 1.0);
    let filled = (r * 1000.0).round() as u16;
    let empty = 1000u16.saturating_sub(filled);
    let mut track = row![].height(height);
    if filled > 0 {
        let f_portion = filled.max(24);
        let e_portion = 1000u16.saturating_sub(f_portion);
        track = track.push(
            container(Space::new().height(height))
                .width(Length::FillPortion(f_portion))
                .height(height)
                .style(move |_| container::Style {
                    background: Some(fill.into()),
                    border: Border {
                        radius: (height * 0.5).into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
        );
        if e_portion > 0 {
            track = track.push(Space::new().width(Length::FillPortion(e_portion)));
        }
    } else if empty > 0 {
        track = track.push(Space::new().width(Fill));
    }
    container(track)
        .width(Fill)
        .height(height)
        .style(move |_| container::Style {
            background: Some(c.raised.into()),
            border: Border {
                width: 1.0,
                color: c.line,
                radius: (height * 0.5).into(),
            },
            ..Default::default()
        })
        .into()
}

pub(crate) fn dashed_track<'a, M: 'a>(height: f32, c: Colors) -> Element<'a, M> {
    let mut dashes = row![].spacing(4).height(height).align_y(Alignment::Center);
    for _ in 0..8 {
        dashes = dashes.push(
            container(Space::new().height(2.0))
                .width(Length::FillPortion(1))
                .height(2.0)
                .style(move |_| container::Style {
                    background: Some(c.muted.into()),
                    ..Default::default()
                }),
        );
    }
    container(dashes)
        .padding([0, 4])
        .width(Fill)
        .height(height)
        .center_y(height)
        .style(move |_| container::Style {
            background: Some(c.raised.into()),
            border: Border {
                width: 1.0,
                color: c.line,
                radius: (height * 0.5).into(),
            },
            ..Default::default()
        })
        .into()
}

/// Upgraded multi-timeframe rounded column chart with recessed column tracks, distinct hairline
/// rendering for unobserved pre-history buckets, and highlighted latest bucket.
/// Uses proportional `FillPortion` vertical sizing so bars fill any `Length` cleanly aligned to Y-axis.
#[allow(dead_code)]
pub(crate) fn bucket_columns<'a, M: 'a>(
    values: &[u64],
    labels: &[String],
    unobserved_prefix: usize,
    height: Length,
    c: Colors,
) -> Element<'a, M> {
    let max = values.iter().copied().max().unwrap_or(0).max(1);
    let len = values.len();
    let spacing = if len >= 40 {
        1
    } else if len >= 24 {
        3
    } else if len >= 12 {
        6
    } else {
        8
    };
    let radius = if len >= 40 {
        1
    } else if len >= 24 {
        2
    } else {
        3
    };
    let mut chart = row![].spacing(spacing).height(height);
    for (i, &v) in values.iter().enumerate() {
        let is_latest = i + 1 == len;
        let unobserved = i < unobserved_prefix && v == 0;
        let bar_color = if unobserved {
            c.border_subtle
        } else if v == 0 {
            c.line
        } else if is_latest {
            c.accent
        } else {
            mix_color(c.accent, c.muted, 0.25)
        };
        let col_inner: Element<'a, M> = if unobserved || v == 0 {
            let hairline = container(Space::new().height(2.0))
                .width(Fill)
                .height(2.0)
                .style(move |_| container::Style {
                    background: Some(bar_color.into()),
                    border: Border {
                        radius: 1.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                });
            column![Space::new().height(Fill), hairline]
                .height(Fill)
                .into()
        } else {
            let fill_p = ((v as f64 / max as f64) * 1000.0)
                .round()
                .clamp(22.0, 1000.0) as u16;
            let empty_p = 1000u16.saturating_sub(fill_p);
            let bar = container(Space::new().height(Fill))
                .width(Fill)
                .height(Length::FillPortion(fill_p))
                .style(move |_| container::Style {
                    background: Some(bar_color.into()),
                    border: Border {
                        radius: radius.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                });
            if empty_p > 0 {
                column![Space::new().height(Length::FillPortion(empty_p)), bar]
                    .height(Fill)
                    .into()
            } else {
                column![bar].height(Fill).into()
            }
        };
        let col = container(col_inner)
            .width(Length::FillPortion(1))
            .height(Fill)
            .style(move |_| container::Style {
                background: Some(if unobserved { c.well } else { c.raised }.into()),
                border: Border {
                    radius: radius.into(),
                    ..Default::default()
                },
                ..Default::default()
            });
        let label = labels
            .get(i)
            .cloned()
            .unwrap_or_else(|| format!("Bucket {}", i + 1));
        let tip = if unobserved {
            format!("{label} · before local log history")
        } else {
            format!("{label} · {} tokens", crate::monitoring::amount(v))
        };
        chart = chart.push(crate::appearance::tip(col, tip, tooltip::Position::Top, c));
    }
    chart.into()
}

/// Upgraded 7-day rounded column chart with recessed column tracks and highlighted final 24h bar.
pub(crate) fn daily_columns<'a, M: 'a>(values: &[u64], height: f32, c: Colors) -> Element<'a, M> {
    let max = values.iter().copied().max().unwrap_or(0).max(1);
    let len = values.len();
    let mut chart = row![].spacing(8).height(height);
    for (i, &v) in values.iter().enumerate() {
        let is_latest = i + 1 == len;
        let bar_color = if v == 0 {
            c.line
        } else if is_latest {
            c.accent
        } else {
            mix_color(c.accent, c.muted, 0.30)
        };
        let h = if v == 0 {
            2.0
        } else {
            (height * (v as f32 / max as f32)).max(4.0)
        };
        let bar = container(Space::new().height(h))
            .width(Fill)
            .height(h)
            .style(move |_| container::Style {
                background: Some(bar_color.into()),
                border: Border {
                    radius: 3.into(),
                    ..Default::default()
                },
                ..Default::default()
            });
        let col = container(column![Space::new().height(Fill), bar].height(height))
            .width(Length::FillPortion(1))
            .height(height)
            .style(move |_| container::Style {
                background: Some(c.raised.into()),
                border: Border {
                    radius: 3.into(),
                    ..Default::default()
                },
                ..Default::default()
            });
        let day_label = if is_latest {
            "Last 24h".to_string()
        } else {
            format!("{} days ago", len - 1 - i)
        };
        chart = chart.push(crate::appearance::tip(
            col,
            format!("{day_label} · {} tokens", crate::monitoring::amount(v)),
            tooltip::Position::Top,
            c,
        ));
    }
    chart.into()
}

/// 100% proportional stacked strip with per-segment hover tooltips (dashed fallback when empty).
pub(crate) fn stacked_bar_titled<'a, M: 'a>(
    segments: &[(Color, f32, String)],
    height: f32,
    c: Colors,
) -> Element<'a, M> {
    let clean: Vec<(Color, f32, String)> = segments
        .iter()
        .filter(|(_, s, _)| s.is_finite() && *s > 0.0)
        .cloned()
        .collect();
    let max_v = clean.iter().map(|(_, s, _)| *s).fold(0.0f32, f32::max);
    let scaled_sum: f64 = if max_v > 0.0 {
        clean
            .iter()
            .map(|(_, s, _)| f64::from(*s) / f64::from(max_v))
            .sum()
    } else {
        0.0
    };
    if !scaled_sum.is_finite() || scaled_sum <= 0.0 {
        return dashed_track(height, c);
    }
    let mut bar = row![].spacing(2).height(height);
    for (col, share, tip) in clean {
        let ratio = (f64::from(share) / f64::from(max_v)) / scaled_sum;
        let portion = (ratio * 1000.0).round().clamp(18.0, 1000.0) as u16;
        let seg = container(Space::new().height(height))
            .width(Fill)
            .height(height)
            .style(move |_| container::Style {
                background: Some(col.into()),
                border: Border {
                    radius: (height * 0.35).into(),
                    ..Default::default()
                },
                ..Default::default()
            });
        bar = bar.push(
            container(crate::appearance::tip(seg, tip, tooltip::Position::Top, c))
                .width(Length::FillPortion(portion))
                .height(height),
        );
    }
    container(bar)
        .width(Fill)
        .height(height)
        .style(move |_| container::Style {
            background: Some(c.raised.into()),
            border: Border {
                radius: (height * 0.4).into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

/// Horizontal capacity bar with a crisp 2px vertical routing-threshold marker; dashed when unknown.
pub(crate) fn threshold_bar<'a, M: 'a>(
    used_pct: Option<f32>,
    threshold_pct: Option<f32>,
    fresh: bool,
    height: f32,
    c: Colors,
) -> Element<'a, M> {
    let Some(used) = used_pct.filter(|v| v.is_finite()) else {
        return dashed_track(height, c);
    };
    let clamped = used.clamp(0.0, 100.0);
    let fill_col = if fresh {
        crate::appearance::semantic_quota_color(clamped, c.accent, c)
    } else {
        c.muted
    };
    let base = rank_bar(clamped / 100.0, fill_col, true, height, c);
    let Some(thresh) = threshold_pct.filter(|v| v.is_finite() && *v > 2.0 && *v < 99.0) else {
        return base;
    };
    let left_p = (thresh * 10.0).round().clamp(10.0, 990.0) as u16;
    let right_p = 1000u16.saturating_sub(left_p);
    let marker =
        container(Space::new().width(2.0).height(height + 4.0)).style(move |_| container::Style {
            background: Some(c.warning.into()),
            border: Border {
                radius: 1.into(),
                ..Default::default()
            },
            ..Default::default()
        });
    let overlay = row![
        Space::new().width(Length::FillPortion(left_p)),
        marker,
        Space::new().width(Length::FillPortion(right_p.max(1))),
    ]
    .width(Fill)
    .height(height + 4.0)
    .align_y(Alignment::Center);
    stack![
        container(base)
            .width(Fill)
            .height(height + 4.0)
            .center_y(height + 4.0),
        overlay,
    ]
    .width(Fill)
    .height(height + 4.0)
    .into()
}

/// Tufte-style stem + dot lollipop time-series with horizontal average reference line and hover tooltips.
#[allow(dead_code)]
pub(crate) fn lollipop_columns<'a, M: 'a>(
    values: &[u64],
    labels: &[String],
    unobserved_prefix: usize,
    height: Length,
    c: Colors,
) -> Element<'a, M> {
    let max = values.iter().copied().max().unwrap_or(0);
    let len = values.len();
    if len == 0 {
        return dashed_track(8.0, c);
    }
    let spacing = if len >= 40 {
        1
    } else if len >= 24 {
        2
    } else if len >= 12 {
        4
    } else {
        6
    };
    let dot_size = if len <= 16 {
        8.0
    } else if len <= 32 {
        6.0
    } else {
        5.0
    };
    let obs_slice = &values[unobserved_prefix.min(len)..];
    let obs_sum: u128 = obs_slice.iter().map(|&v| u128::from(v)).sum();
    let obs_avg = (obs_sum / obs_slice.len().max(1) as u128) as u64;

    let mut cols = row![].spacing(spacing).height(height).width(Fill);
    for (i, &v) in values.iter().enumerate() {
        let is_latest = i + 1 == len;
        let is_peak = max > 0 && v == max;
        let unobserved = i < unobserved_prefix && v == 0;
        let dot_col = if unobserved {
            c.border_subtle
        } else if v == 0 {
            c.line
        } else if is_peak || is_latest {
            c.accent
        } else {
            mix_color(c.accent, c.positive, 0.35)
        };
        let stem_col = mix_color(dot_col, c.line, 0.45);
        let inner: Element<'a, M> = if unobserved || v == 0 || max == 0 {
            let dot = container(Space::new().width(dot_size * 0.65).height(dot_size * 0.65)).style(
                move |_| container::Style {
                    background: Some(dot_col.into()),
                    border: Border {
                        radius: (dot_size * 0.5).into(),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            );
            column![Space::new().height(Fill), dot]
                .align_x(Alignment::Center)
                .width(Fill)
                .height(Fill)
                .into()
        } else {
            let fill_p = ((v as f64 / max as f64) * 1000.0)
                .round()
                .clamp(45.0, 1000.0) as u16;
            let empty_p = 1000u16.saturating_sub(fill_p);
            let dot = container(Space::new().width(dot_size).height(dot_size)).style(move |_| {
                container::Style {
                    background: Some(dot_col.into()),
                    border: Border {
                        radius: (dot_size * 0.5).into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }
            });
            let stem = container(Space::new().width(2.0).height(Fill))
                .width(2.0)
                .height(Fill)
                .style(move |_| container::Style {
                    background: Some(stem_col.into()),
                    border: Border {
                        radius: 1.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                });
            let stem_col_widget = column![dot, stem]
                .align_x(Alignment::Center)
                .width(Fill)
                .height(Length::FillPortion(fill_p));
            if empty_p > 0 {
                column![
                    Space::new().height(Length::FillPortion(empty_p)),
                    stem_col_widget
                ]
                .align_x(Alignment::Center)
                .width(Fill)
                .height(Fill)
                .into()
            } else {
                column![stem_col_widget]
                    .align_x(Alignment::Center)
                    .width(Fill)
                    .height(Fill)
                    .into()
            }
        };
        let slot = container(inner).width(Length::FillPortion(1)).height(Fill);
        let label = labels
            .get(i)
            .cloned()
            .unwrap_or_else(|| format!("Bucket {}", i + 1));
        let tip = if unobserved {
            format!("{label} · before local log history")
        } else {
            format!("{label} · {} tokens", crate::monitoring::amount(v))
        };
        cols = cols.push(crate::appearance::tip(slot, tip, tooltip::Position::Top, c));
    }

    if max == 0 || obs_avg == 0 {
        return cols.into();
    }
    // Subtle dashed horizontal average reference line behind the stems.
    let avg_p = ((obs_avg as f64 / max as f64) * 1000.0)
        .round()
        .clamp(40.0, 960.0) as u16;
    let above_p = 1000u16.saturating_sub(avg_p).max(1);
    let mut avg_dashes = row![].spacing(5).width(Fill).height(1.0);
    for _ in 0..24 {
        avg_dashes = avg_dashes.push(
            container(Space::new().height(1.0))
                .width(Length::FillPortion(1))
                .height(1.0)
                .style(move |_| container::Style {
                    background: Some(c.line.into()),
                    ..Default::default()
                }),
        );
    }
    let avg_overlay = column![
        Space::new().height(Length::FillPortion(above_p)),
        avg_dashes,
        Space::new().height(Length::FillPortion(avg_p)),
    ]
    .width(Fill)
    .height(height);
    stack![avg_overlay, cols].width(Fill).height(height).into()
}

/// Transparent hover hit-strip over GPU time-series charts (all 6 timeframes)
/// showing the exact bucket or slice peak with opaque styled tooltips.
fn dense_hover_overlay<'a, M: 'a>(
    values: &[u64],
    labels: &[String],
    unobserved_prefix: usize,
    unit_short: &str,
    height: Length,
    c: Colors,
) -> Element<'a, M> {
    let len = values.len();
    if len == 0 {
        return Space::new().width(Fill).height(height).into();
    }
    let slices = 96usize.min(len).max(1);
    let mut cols = row![].width(Fill).height(height);
    for s in 0..slices {
        let start = s * len / slices;
        let end = ((s + 1) * len / slices).max(start + 1).min(len);
        let all_unobs = end <= unobserved_prefix;
        let mut peak_idx = start;
        let mut peak_val = 0u64;
        let mut sum: u128 = 0;
        let mut obs_count: u128 = 0;
        for (idx, &v) in values[start..end].iter().enumerate() {
            let abs = start + idx;
            if abs < unobserved_prefix && v == 0 {
                continue;
            }
            sum = sum.saturating_add(u128::from(v));
            obs_count += 1;
            if v >= peak_val {
                peak_val = v;
                peak_idx = abs;
            }
        }
        let span_count = obs_count.max(1);
        let slice_avg = (sum / span_count) as u64;
        let peak_label = labels
            .get(peak_idx)
            .cloned()
            .unwrap_or_else(|| format!("Bucket {}", peak_idx + 1));
        let tip = if all_unobs {
            let first = labels.get(start).map(String::as_str).unwrap_or("Window");
            format!("{first} · before local log history")
        } else if end - start == 1 {
            format!(
                "{peak_label} · {} tok/{unit_short}",
                crate::monitoring::amount(peak_val)
            )
        } else if peak_val == 0 {
            let first = labels.get(start).map(String::as_str).unwrap_or("Window");
            format!("{first} · 0 tok/{unit_short}")
        } else {
            format!(
                "{peak_label} · Peak {}/{unit_short} (slice avg {}/{unit_short})",
                crate::monitoring::amount(peak_val),
                crate::monitoring::amount(slice_avg)
            )
        };
        let hit = container(Space::new().width(Fill).height(Fill))
            .width(Length::FillPortion(1))
            .height(Fill);
        cols = cols.push(crate::appearance::tip(hit, tip, tooltip::Position::Top, c));
    }
    cols.into()
}

/// Unified high-resolution GPU thermal time-series chart across Area, Bars, and Lollipop
/// for every timeframe (1h, 24h, 7d, 30d, 90d, 1y) with opaque hover tooltips.
#[allow(clippy::too_many_arguments)]
pub(crate) fn time_series_chart<'a, M: 'a>(
    viz: TimeSeriesViz,
    values: &[u64],
    labels: &[String],
    unobserved_prefix: usize,
    unit_short: &str,
    height: Length,
    theme: DesktopTheme,
    c: Colors,
) -> Element<'a, M> {
    time_series_chart_with_convection(
        viz,
        values,
        labels,
        unobserved_prefix,
        unit_short,
        height,
        theme,
        c,
        0.0,
        0.0,
    )
}

/// Live-usage variant of [`time_series_chart`] with optional GPU thermal convection shimmer/motes.
#[allow(dead_code, clippy::too_many_arguments)]
pub(crate) fn time_series_chart_with_convection<'a, M: 'a>(
    viz: TimeSeriesViz,
    values: &[u64],
    labels: &[String],
    unobserved_prefix: usize,
    unit_short: &str,
    height: Length,
    theme: DesktopTheme,
    c: Colors,
    convection_intensity: f32,
    time: f32,
) -> Element<'a, M> {
    let style = match viz {
        TimeSeriesViz::Area => 0,
        TimeSeriesViz::Bars => 1,
        TimeSeriesViz::Lollipop => 2,
    };
    let gpu = shader(
        AreaChart::new(values.to_vec(), unobserved_prefix, style, theme, c)
            .with_convection(convection_intensity)
            .with_time(time),
    )
    .width(Fill)
    .height(height);
    let overlay = dense_hover_overlay(values, labels, unobserved_prefix, unit_short, height, c);
    stack![gpu, overlay].width(Fill).height(height).into()
}

/// Scale sanitized USD values into `[0..=100_000]` without intermediate `+Inf` overflow on subnormals.
fn scale_usd_for_area(clean: &[f64], max: f64) -> Vec<u64> {
    if !(max.is_finite() && max > 0.0) {
        return vec![0; clean.len()];
    }
    clean
        .iter()
        .map(|&v| ((v / max) * 100_000.0).round().clamp(0.0, 100_000.0) as u64)
        .collect()
}

/// USD-denominated series chart (for OpenRouter deltas & 7-day burn) supporting Bars, Area, and Lollipop.
pub(crate) fn usd_series_chart<'a, M: 'a>(
    viz: TimeSeriesViz,
    values: &[f64],
    labels: &[String],
    height: f32,
    theme: DesktopTheme,
    c: Colors,
) -> Element<'a, M> {
    let clean: Vec<f64> = values
        .iter()
        .map(|&v| if v.is_finite() && v > 0.0 { v } else { 0.0 })
        .collect();
    let max = clean.iter().copied().fold(0.0f64, f64::max);
    if matches!(viz, TimeSeriesViz::Area) {
        let scaled = scale_usd_for_area(&clean, max);
        return shader(AreaChart::new(scaled, 0, 0, theme, c))
            .width(Fill)
            .height(height)
            .into();
    }
    let len = clean.len();
    if len == 0 {
        return dashed_track(8.0, c);
    }
    let spacing = if len >= 20 { 3 } else { 6 };
    let mut row_el = row![].spacing(spacing).height(height).width(Fill);
    for (i, &v) in clean.iter().enumerate() {
        let is_latest = i + 1 == len;
        let is_peak = max > 0.0 && (v - max).abs() < 1e-12;
        let col_color = if v <= 0.0 {
            c.line
        } else if is_latest || is_peak {
            c.accent
        } else {
            mix_color(c.accent, c.muted, 0.25)
        };
        let ratio = if max > 0.0 {
            (v / max).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let inner: Element<'a, M> = match viz {
            TimeSeriesViz::Lollipop => {
                let dot_sz = if len <= 12 { 7.0 } else { 5.0 };
                if v <= 0.0 {
                    let dot = container(Space::new().width(dot_sz * 0.7).height(dot_sz * 0.7))
                        .style(move |_| container::Style {
                            background: Some(col_color.into()),
                            border: Border {
                                radius: (dot_sz * 0.5).into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        });
                    column![Space::new().height(Fill), dot]
                        .align_x(Alignment::Center)
                        .height(Fill)
                        .into()
                } else {
                    let fill_p = (ratio * 1000.0).round().clamp(50.0, 1000.0) as u16;
                    let empty_p = 1000u16.saturating_sub(fill_p);
                    let dot =
                        container(Space::new().width(dot_sz).height(dot_sz)).style(move |_| {
                            container::Style {
                                background: Some(col_color.into()),
                                border: Border {
                                    radius: (dot_sz * 0.5).into(),
                                    ..Default::default()
                                },
                                ..Default::default()
                            }
                        });
                    let stem = container(Space::new().width(2.0).height(Fill))
                        .width(2.0)
                        .height(Fill)
                        .style(move |_| container::Style {
                            background: Some(mix_color(col_color, c.line, 0.45).into()),
                            ..Default::default()
                        });
                    let body = column![dot, stem]
                        .align_x(Alignment::Center)
                        .width(Fill)
                        .height(Length::FillPortion(fill_p));
                    if empty_p > 0 {
                        column![Space::new().height(Length::FillPortion(empty_p)), body]
                            .align_x(Alignment::Center)
                            .width(Fill)
                            .height(Fill)
                            .into()
                    } else {
                        column![body]
                            .align_x(Alignment::Center)
                            .width(Fill)
                            .height(Fill)
                            .into()
                    }
                }
            }
            _ => {
                let fill_p = if v <= 0.0 {
                    0u16
                } else {
                    (ratio * 1000.0).round().clamp(30.0, 1000.0) as u16
                };
                if fill_p == 0 {
                    let hairline = container(Space::new().height(2.0))
                        .width(Fill)
                        .height(2.0)
                        .style(move |_| container::Style {
                            background: Some(c.line.into()),
                            ..Default::default()
                        });
                    column![Space::new().height(Fill), hairline]
                        .height(Fill)
                        .into()
                } else {
                    let empty_p = 1000u16.saturating_sub(fill_p);
                    let bar = container(Space::new().height(Fill))
                        .width(Fill)
                        .height(Length::FillPortion(fill_p))
                        .style(move |_| container::Style {
                            background: Some(col_color.into()),
                            border: Border {
                                radius: 3.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        });
                    if empty_p > 0 {
                        column![Space::new().height(Length::FillPortion(empty_p)), bar]
                            .height(Fill)
                            .into()
                    } else {
                        column![bar].height(Fill).into()
                    }
                }
            }
        };
        let slot = container(inner)
            .width(Length::FillPortion(1))
            .height(Fill)
            .style(move |_| container::Style {
                background: Some(
                    if matches!(viz, TimeSeriesViz::Lollipop) {
                        Color::TRANSPARENT
                    } else {
                        c.raised
                    }
                    .into(),
                ),
                border: Border {
                    radius: 3.into(),
                    ..Default::default()
                },
                ..Default::default()
            });
        let label = labels
            .get(i)
            .cloned()
            .unwrap_or_else(|| format!("Bucket {}", i + 1));
        row_el = row_el.push(crate::appearance::tip(
            slot,
            format!("{label} · ${v:.4}"),
            tooltip::Position::Top,
            c,
        ));
    }
    row_el.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::colors;

    #[test]
    fn shader_uniforms_are_16_byte_aligned_and_sanitize_hostile_inputs() {
        assert_eq!(std::mem::size_of::<DonutUniform>() % 16, 0);
        assert_eq!(std::mem::size_of::<AreaUniform>() % 16, 0);

        let c = colors(DesktopTheme::Graphite);
        let donut = DonutChart {
            segments: vec![(c.accent, f32::NAN), (c.positive, -1.0), (c.ink, 5.0)],
            theme: DesktopTheme::Graphite,
            colors: c,
        };
        let du = donut.uniform(
            Rectangle::new(iced::Point::ORIGIN, iced::Size::new(0.0, f32::NAN)),
            true,
        );
        assert_eq!(du.count, 1);
        assert_eq!(du.width, 1.0);
        assert_eq!(du.height, 1.0);
        assert!((du.shares_lo[0] - 1.0).abs() < 1e-5);

        // Overflow-safe normalization when multiple segments are f32::MAX.
        let huge = DonutChart {
            segments: vec![(c.accent, f32::MAX), (c.positive, f32::MAX)],
            theme: DesktopTheme::Graphite,
            colors: c,
        };
        let hu = huge.uniform(
            Rectangle::new(iced::Point::ORIGIN, iced::Size::new(146.0, 146.0)),
            true,
        );
        assert_eq!(hu.count, 2);
        assert!((hu.shares_lo[0] - 0.5).abs() < 1e-5);
        assert!((hu.shares_lo[1] - 0.5).abs() < 1e-5);

        let area = AreaChart::new(
            vec![0, 10, 50, 25],
            99,
            0,
            DesktopTheme::Paper,
            colors(DesktopTheme::Paper),
        );
        let au = area.uniform(
            Rectangle::new(iced::Point::ORIGIN, iced::Size::new(500.0, 90.0)),
            true,
        );
        assert_eq!(au.has_data, 1);
        assert_eq!(au.peak_idx, 2);
        assert_eq!(au.theme_mode, 2);
        assert_eq!(au.unobs_count, 4, "unobs_count must clamp to count");
        assert_eq!(au.convection_intensity, 0.0);
        assert_eq!(au.time, 0.0);
        assert_eq!(au._pad0, 0.0);
        assert_eq!(au._pad1, 0.0);
        assert!((au.samples[0][2] - 1.0).abs() < 1e-5);

        // Full 24h per-minute timeline (1,440 samples) must pack without truncation.
        let mut day_mins = vec![0u64; 1440];
        day_mins[0] = 250;
        day_mins[720] = 1_000;
        day_mins[1439] = 500;
        let dense = AreaChart::new(
            day_mins,
            0,
            1,
            DesktopTheme::DreSynth,
            colors(DesktopTheme::DreSynth),
        );
        let du24 = dense.uniform(
            Rectangle::new(iced::Point::ORIGIN, iced::Size::new(600.0, 140.0)),
            true,
        );
        assert_eq!(du24.count, 1440);
        assert_eq!(du24.peak_idx, 720);
        assert_eq!(du24.viz_style, 1);
        assert!((du24.samples[0][0] - 0.25).abs() < 1e-5);
        assert!((du24.samples[180][0] - 1.0).abs() < 1e-5);
        assert!((du24.samples[359][3] - 0.5).abs() < 1e-5);

        // Model slot colors stay visually separable even on Grok's neutral slate palette.
        for theme in DesktopTheme::ALL {
            let grok_c = crate::appearance::provider_colors("grok", colors(theme));
            let s0 = model_slot_color(0, grok_c);
            let s1 = model_slot_color(1, grok_c);
            let s2 = model_slot_color(2, grok_c);
            let dist = |a: Color, b: Color| {
                ((a.r - b.r).powi(2) + (a.g - b.g).powi(2) + (a.b - b.b).powi(2)).sqrt()
            };
            assert!(
                dist(s0, s1) > 0.14 && dist(s0, s2) > 0.14 && dist(s1, s2) > 0.14,
                "Grok model slots 0..2 must remain visually distinct on {theme:?}"
            );
        }

        // Subnormal/tiny positive USD values must preserve exact proportions without +Inf overflow.
        let sub = [0.0, 1e-306, 2e-306];
        assert_eq!(scale_usd_for_area(&sub, 2e-306), vec![0, 50_000, 100_000]);
    }

    #[test]
    fn convection_for_burn_rate_boundaries_and_sanitization() {
        // Disabled or non-finite or below 100k -> 0.0.
        assert_eq!(convection_for_burn_rate(500_000.0, false), 0.0);
        assert_eq!(convection_for_burn_rate(2_000_000.0, false), 0.0);
        assert_eq!(convection_for_burn_rate(f64::NAN, true), 0.0);
        assert_eq!(convection_for_burn_rate(f64::INFINITY, true), 0.0);
        assert_eq!(convection_for_burn_rate(f64::NEG_INFINITY, true), 0.0);
        assert_eq!(convection_for_burn_rate(-10_000.0, true), 0.0);
        assert_eq!(convection_for_burn_rate(0.0, true), 0.0);
        assert_eq!(convection_for_burn_rate(99_999.9, true), 0.0);

        // 100k..1M smooth ramp from 0.15..1.0.
        let at_100k = convection_for_burn_rate(100_000.0, true);
        let at_250k = convection_for_burn_rate(250_000.0, true);
        let at_550k = convection_for_burn_rate(550_000.0, true);
        let at_850k = convection_for_burn_rate(850_000.0, true);
        let at_1m = convection_for_burn_rate(1_000_000.0, true);
        let at_5m = convection_for_burn_rate(5_000_000.0, true);

        assert!((at_100k - 0.15).abs() < 1e-6);
        assert!((at_550k - 0.575).abs() < 1e-6);
        assert_eq!(at_1m, 1.0);
        assert_eq!(at_5m, 1.0);
        assert!(at_100k < at_250k && at_250k < at_550k && at_550k < at_850k && at_850k < at_1m);
    }

    #[test]
    fn area_chart_convection_builder_sanitizes_hostile_inputs_and_alignment() {
        assert_eq!(std::mem::size_of::<AreaUniform>(), 5872);
        assert_eq!(std::mem::size_of::<AreaUniform>() % 16, 0);

        let bounds = Rectangle::new(iced::Point::ORIGIN, iced::Size::new(480.0, 120.0));
        let c = colors(DesktopTheme::Graphite);

        // Hostile NaN/Inf/negative/out-of-range inputs fail closed cleanly.
        let hostile = AreaChart::new(vec![10, 40, 20], 0, 0, DesktopTheme::Graphite, c)
            .with_convection(f32::NAN)
            .with_time(f32::INFINITY);
        let hu = hostile.uniform(bounds, true);
        assert_eq!(hu.convection_intensity, 0.0);
        assert_eq!(hu.time, 0.0);

        let clamped_hi = AreaChart::new(vec![10, 40, 20], 0, 0, DesktopTheme::Midnight, c)
            .with_convection(9.5)
            .with_time(6012.5);
        let cu = clamped_hi.uniform(bounds, true);
        assert_eq!(cu.convection_intensity, 1.0);
        assert!((cu.time - 12.5).abs() < 1e-4);

        let clamped_lo = AreaChart::new(vec![10, 40, 20], 0, 1, DesktopTheme::Paper, c)
            .with_convection(-3.0)
            .with_time(-1.5);
        let lu = clamped_lo.uniform(bounds, true);
        assert_eq!(lu.convection_intensity, 0.0);
        assert!((lu.time - 5998.5).abs() < 1e-3);

        // Direct field mutation with NaN/Inf also sanitizes at the uniform boundary.
        let mut mutated = AreaChart::new(vec![10, 40, 20], 0, 0, DesktopTheme::Pedurple, c);
        mutated.convection_intensity = f32::INFINITY;
        mutated.time = f32::NAN;
        let mu = mutated.uniform(bounds, false);
        assert_eq!(mu.convection_intensity, 0.0);
        assert_eq!(mu.time, 0.0);
    }

    #[tokio::test]
    async fn charts_wgsl_compiles_for_donut_and_area_pipelines() {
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
        let _donut = <DonutPipeline as shader::Pipeline>::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
        );
        let _area = <AreaPipeline as shader::Pipeline>::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
        );
        let err = device.pop_error_scope().await;
        assert!(err.is_none(), "charts.wgsl validation failed: {err:?}");
    }
}
