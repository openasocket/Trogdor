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
        buoyancy: 135.0,
        vorticity_eps: 30.0,
        cooling_k: 3.4,
        fuel_burn: 4.6,
        vel_damping: 0.984,
        curl_noise: 42.0,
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
}

impl StepInput {
    pub fn hearth(dt: f32, time: f32, intensity: f32) -> Self {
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
        assert_eq!(std::mem::size_of::<SimParams>(), 80);
        let hearth_bytes = SimConfig::HEARTH.width as u64 * SimConfig::HEARTH.height as u64 * 48;
        let flame_bytes =
            SimConfig::FLAMETHROWER.width as u64 * SimConfig::FLAMETHROWER.height as u64 * 48;
        assert!(hearth_bytes + flame_bytes < 3_500_000);
        assert_eq!(SimConfig::HEARTH.width % 8, 0);
        assert_eq!(SimConfig::HEARTH.height % 8, 0);
        assert_eq!(SimConfig::FLAMETHROWER.width % 8, 0);
        assert_eq!(SimConfig::FLAMETHROWER.height % 8, 0);
    }
}
