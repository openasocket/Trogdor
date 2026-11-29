//! Zero-dependency GPU-antialiased chart shaders (donut ring + smooth area spline)
//! and sleek native Iced stacked/ranked bar primitives.
use crate::appearance::Colors;
use iced::{
    Alignment, Border, Color, Element, Fill, Length, Rectangle, mouse, wgpu,
    widget::{Space, column, container, row, shader, text, tooltip},
};
use trogdor::model::DesktopTheme;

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

/// Restrained cohesive 6-slot palette derived from theme tokens (no rainbow slop).
pub(crate) fn model_slot_color(slot: usize, c: Colors) -> Color {
    match slot {
        0 => c.accent,
        1 => c.positive,
        2 => mix_color(c.accent, c.ink, 0.34),
        3 => mix_color(c.positive, c.accent, 0.50),
        4 => mix_color(c.muted, c.ink, 0.28),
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

impl<Message> shader::Program<Message> for DonutChart {
    type State = ();
    type Primitive = Self;
    fn draw(&self, _: &(), _: mouse::Cursor, _: Rectangle) -> Self {
        self.clone()
    }
}

pub(crate) struct DonutPipeline {
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    bind: wgpu::BindGroup,
    is_srgb: bool,
    draw_active: bool,
}

impl shader::Pipeline for DonutPipeline {
    fn new(device: &wgpu::Device, _: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Trogdor donut chart"),
            source: wgpu::ShaderSource::Wgsl(include_str!("charts.wgsl").into()),
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Donut uniform"),
            size: std::mem::size_of::<DonutUniform>() as u64,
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
            uniform,
            bind,
            is_srgb: format.is_srgb(),
            draw_active: false,
        }
    }
}

impl shader::Primitive for DonutChart {
    type Pipeline = DonutPipeline;
    fn prepare(
        &self,
        pipeline: &mut DonutPipeline,
        _: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        _: &shader::Viewport,
    ) {
        pipeline.draw_active = bounds.width.is_finite()
            && bounds.height.is_finite()
            && bounds.width >= 1.0
            && bounds.height >= 1.0;
        if !pipeline.draw_active {
            return;
        }
        let u = self.uniform(*bounds, pipeline.is_srgb);
        queue.write_buffer(&pipeline.uniform, 0, bytemuck::bytes_of(&u));
    }
    fn draw(&self, pipeline: &DonutPipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        if !pipeline.draw_active {
            return false;
        }
        pass.set_pipeline(&pipeline.pipeline);
        pass.set_bind_group(0, &pipeline.bind, &[]);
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
    }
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
    _pad0: f32,
    _pad1: f32,
    cool_color: [f32; 4],
    mid_color: [f32; 4],
    hot_color: [f32; 4],
    line_color: [f32; 4],
    samples: [[f32; 4]; 15],
}

#[derive(Debug, Clone)]
pub(crate) struct AreaChart {
    pub values: Vec<u64>,
    pub theme: DesktopTheme,
    pub colors: Colors,
}

impl AreaChart {
    fn uniform(&self, bounds: Rectangle, is_srgb: bool) -> AreaUniform {
        let slice: &[u64] = if self.values.len() > 60 {
            &self.values[self.values.len() - 60..]
        } else {
            &self.values
        };
        let max_val = slice.iter().copied().max().unwrap_or(0);
        let mut peak_idx = 0usize;
        if max_val > 0 {
            for (i, &v) in slice.iter().enumerate() {
                if v == max_val {
                    peak_idx = i;
                }
            }
        }
        let mut packed = [[0.0f32; 4]; 15];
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
        };
        AreaUniform {
            count: slice.len().max(1) as u32,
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

impl<Message> shader::Program<Message> for AreaChart {
    type State = ();
    type Primitive = Self;
    fn draw(&self, _: &(), _: mouse::Cursor, _: Rectangle) -> Self {
        self.clone()
    }
}

pub(crate) struct AreaPipeline {
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    bind: wgpu::BindGroup,
    is_srgb: bool,
    draw_active: bool,
}

impl shader::Pipeline for AreaPipeline {
    fn new(device: &wgpu::Device, _: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Trogdor area chart"),
            source: wgpu::ShaderSource::Wgsl(include_str!("charts.wgsl").into()),
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Area uniform"),
            size: std::mem::size_of::<AreaUniform>() as u64,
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
            uniform,
            bind,
            is_srgb: format.is_srgb(),
            draw_active: false,
        }
    }
}

impl shader::Primitive for AreaChart {
    type Pipeline = AreaPipeline;
    fn prepare(
        &self,
        pipeline: &mut AreaPipeline,
        _: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        _: &shader::Viewport,
    ) {
        pipeline.draw_active = bounds.width.is_finite()
            && bounds.height.is_finite()
            && bounds.width >= 1.0
            && bounds.height >= 1.0;
        if !pipeline.draw_active {
            return;
        }
        let u = self.uniform(*bounds, pipeline.is_srgb);
        queue.write_buffer(&pipeline.uniform, 0, bytemuck::bytes_of(&u));
    }
    fn draw(&self, pipeline: &AreaPipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        if !pipeline.draw_active {
            return false;
        }
        pass.set_pipeline(&pipeline.pipeline);
        pass.set_bind_group(0, &pipeline.bind, &[]);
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
pub(crate) fn bucket_columns<'a, M: 'a>(
    values: &[u64],
    labels: &[String],
    unobserved_prefix: usize,
    height: Length,
    c: Colors,
) -> Element<'a, M> {
    let max = values.iter().copied().max().unwrap_or(0).max(1);
    let len = values.len();
    let spacing = if len >= 24 {
        3
    } else if len >= 12 {
        6
    } else {
        8
    };
    let radius = if len >= 24 { 2 } else { 3 };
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
        chart = chart.push(tooltip(col, text(tip).size(12), tooltip::Position::Top));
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
        chart = chart.push(tooltip(
            col,
            text(format!(
                "{day_label} · {} tokens",
                crate::monitoring::amount(v)
            ))
            .size(12),
            tooltip::Position::Top,
        ));
    }
    chart.into()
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

        let area = AreaChart {
            values: vec![0, 10, 50, 25],
            theme: DesktopTheme::Paper,
            colors: colors(DesktopTheme::Paper),
        };
        let au = area.uniform(
            Rectangle::new(iced::Point::ORIGIN, iced::Size::new(500.0, 90.0)),
            true,
        );
        assert_eq!(au.has_data, 1);
        assert_eq!(au.peak_idx, 2);
        assert_eq!(au.theme_mode, 2);
        assert!((au.samples[0][2] - 1.0).abs() < 1e-5);
    }
}
