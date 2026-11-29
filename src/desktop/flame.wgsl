struct Burn {
    time: f32,
    intensity: f32,
    width: f32,
    height: f32,
    theme_mode: f32,
    is_srgb: f32,
    scale_factor: f32,
    _pad0: f32,
}

@group(0) @binding(0) var<uniform> burn: Burn;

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

// DX12/SPIR-V safe power (avoids exp2(e * log2(0.0)) NaN on fast-math GPU drivers).
fn safe_pow(x: f32, e: f32) -> f32 {
    return select(0.0, pow(max(x, 1e-6), e), x > 0.0);
}

fn safe_pow3(v: vec3f, e: f32) -> vec3f {
    return vec3f(safe_pow(v.x, e), safe_pow(v.y, e), safe_pow(v.z, e));
}

// Fast sin-free, rsqrt-free Ken Perlin 3D integer gradient dot product:
// zero SFU ops, zero divide-by-zero, exact isotropic cube-edge gradients.
fn grad3_dot(i: vec3<i32>, f: vec3f) -> f32 {
    var h = bitcast<u32>(i.x) * 374761393u
        + bitcast<u32>(i.y) * 668265263u
        + bitcast<u32>(i.z) * 2147483647u;
    h = (h ^ (h >> 13u)) * 1274126177u;
    h = h ^ (h >> 16u);
    let g = h & 15u;
    let u = select(f.y, f.x, g < 8u);
    let v = select(select(f.z, f.x, g == 12u || g == 14u), f.y, g < 4u);
    let s0 = select(u, -u, (g & 1u) != 0u);
    let s1 = select(v, -v, (g & 2u) != 0u);
    return s0 + s1;
}

// Smooth C2 quintic 3D gradient noise (analytic per physical pixel: zero pixelation).
fn grad_noise3(p: vec3f) -> f32 {
    let fl = floor(p);
    let i = vec3<i32>(fl);
    let f = p - fl;
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);

    let n000 = grad3_dot(i + vec3<i32>(0, 0, 0), f - vec3f(0.0, 0.0, 0.0));
    let n100 = grad3_dot(i + vec3<i32>(1, 0, 0), f - vec3f(1.0, 0.0, 0.0));
    let n010 = grad3_dot(i + vec3<i32>(0, 1, 0), f - vec3f(0.0, 1.0, 0.0));
    let n110 = grad3_dot(i + vec3<i32>(1, 1, 0), f - vec3f(1.0, 1.0, 0.0));
    let n001 = grad3_dot(i + vec3<i32>(0, 0, 1), f - vec3f(0.0, 0.0, 1.0));
    let n101 = grad3_dot(i + vec3<i32>(1, 0, 1), f - vec3f(1.0, 0.0, 1.0));
    let n011 = grad3_dot(i + vec3<i32>(0, 1, 1), f - vec3f(0.0, 1.0, 1.0));
    let n111 = grad3_dot(i + vec3<i32>(1, 1, 1), f - vec3f(1.0, 1.0, 1.0));

    let nx00 = mix(n000, n100, u.x);
    let nx10 = mix(n010, n110, u.x);
    let nx01 = mix(n001, n101, u.x);
    let nx11 = mix(n011, n111, u.x);
    let nxy0 = mix(nx00, nx10, u.y);
    let nxy1 = mix(nx01, nx11, u.y);
    return clamp(mix(nxy0, nxy1, u.z) * 0.45 + 0.5, 0.0, 1.0);
}

// Orthonormal 3D rotation breaks axis alignment between turbulent octaves.
fn rot3(p: vec3f) -> vec3f {
    return vec3f(
         0.80 * p.x - 0.60 * p.z,
         0.36 * p.x + 0.80 * p.y + 0.48 * p.z,
         0.48 * p.x - 0.60 * p.y + 0.64 * p.z,
    );
}

// Smooth polynomial min blends multi-tongue flame signed distances organically.
fn smin(a: f32, b: f32, k: f32) -> f32 {
    let h = clamp(0.5 + 0.5 * (b - a) / max(k, 1e-4), 0.0, 1.0);
    return mix(b, a, h) - k * h * (1.0 - h);
}

// Fast 2-octave 3D buoyancy vortex warp (integrated-GPU friendly, 60fps safe).
fn vortex_fbm(p_in: vec3f) -> f32 {
    let n0 = grad_noise3(p_in);
    let p1 = rot3(p_in * 1.96) + vec3f(7.3, 11.1, 4.7);
    let n1 = grad_noise3(p1);
    return n0 * 0.66 + n1 * 0.34;
}

// 4-octave 3D turbulent combustion field (skips 4th octave on tiny viewports):
// returns vec2f(turbulent_billow, curved_flame_sheet_ridge).
fn combustion_noise(p_in: vec3f, fine_w: f32) -> vec2f {
    var p = p_in;
    var billow = 0.0;
    var b_norm = 0.0;
    var sheet = 0.0;
    var s_norm = 0.0;

    let amps = array<f32, 4>(0.45, 0.28, 0.17, 0.10 * fine_w);
    let count = select(3, 4, fine_w >= 0.05);
    for (var i = 0; i < count; i = i + 1) {
        let g = grad_noise3(p);
        let c = g * 2.0 - 1.0;
        // Thin glowing diffusion-flame fold (C-infinity smooth, zero aliasing).
        let r = clamp(1.0 - sqrt(c * c + 0.025), 0.0, 1.0);
        let sr = r * r * (3.0 - 2.0 * r);
        let a = amps[i];
        billow = billow + g * a;
        b_norm = b_norm + a;
        let sa = a * (0.76 + 0.24 * f32(i));
        sheet = sheet + sr * sa;
        s_norm = s_norm + sa;
        p = rot3(p * 2.04) + vec3f(9.1, 14.3, 6.7);
    }
    return vec2f(billow / max(b_norm, 1e-4), sheet / max(s_norm, 1e-4));
}

// Calibrated linear-HDR per-theme fire ramps (tuned so ACES preserves rich color saturation
// across 70% of the flame and reserves incandescent white strictly for the hottest filaments):
//   0 = Graphite : natural wood/hearth fire (deep cherry -> scarlet -> molten orange -> gold -> cream)
//   1 = Midnight : electric plasma blue fire (deep indigo -> royal cobalt -> sapphire -> cyan -> ice-white)
//   2 = Paper    : studio crimson-copper fire (smoky wine -> deep crimson -> terracotta -> burnished amber)
fn theme_fire_hdr(temp: f32, theme_mode: f32) -> vec3f {
    let t = clamp(temp, 0.0, 1.0);

    if (theme_mode > 0.5 && theme_mode < 1.5) {
        // Midnight — 100% electric blue / cobalt / sapphire / cyan fire (zero orange).
        let c0 = vec3f(0.008, 0.024, 0.180);
        let c1 = vec3f(0.028, 0.180, 0.960);
        let c2 = vec3f(0.080, 0.580, 1.920);
        let c3 = vec3f(0.380, 1.520, 2.850);
        let c4 = vec3f(1.850, 3.100, 3.900);
        var col = mix(c0, c1, smoothstep(0.04, 0.30, t));
        col = mix(col, c2, smoothstep(0.28, 0.58, t));
        col = mix(col, c3, smoothstep(0.56, 0.84, t));
        col = mix(col, c4, smoothstep(0.84, 1.00, t));
        return col;
    }

    if (theme_mode >= 1.5) {
        // Paper — rich studio wine-crimson -> terracotta-vermilion -> burnished copper-amber.
        let c0 = vec3f(0.100, 0.010, 0.022);
        let c1 = vec3f(0.540, 0.036, 0.028);
        let c2 = vec3f(1.220, 0.165, 0.028);
        let c3 = vec3f(2.050, 0.620, 0.075);
        let c4 = vec3f(2.950, 1.720, 0.620);
        var col = mix(c0, c1, smoothstep(0.04, 0.30, t));
        col = mix(col, c2, smoothstep(0.28, 0.58, t));
        col = mix(col, c3, smoothstep(0.56, 0.84, t));
        col = mix(col, c4, smoothstep(0.84, 1.00, t));
        return col;
    }

    // Graphite — photorealistic natural hearth fire (deep crimson -> vermilion -> orange -> gold -> cream).
    let c0 = vec3f(0.080, 0.004, 0.001);
    let c1 = vec3f(0.760, 0.042, 0.002);
    let c2 = vec3f(1.780, 0.320, 0.012);
    let c3 = vec3f(2.850, 1.180, 0.120);
    let c4 = vec3f(3.850, 3.050, 1.650);
    var col = mix(c0, c1, smoothstep(0.04, 0.30, t));
    col = mix(col, c2, smoothstep(0.28, 0.58, t));
    col = mix(col, c3, smoothstep(0.56, 0.84, t));
    col = mix(col, c4, smoothstep(0.84, 1.00, t));
    return col;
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
    if (burn.is_srgb > 0.5) {
        return c;
    }
    return safe_pow3(c, 1.0 / 2.2);
}

// Signed distance to a single organic curving 3D flame tongue (tapered teardrop column with sway).
fn tongue_sdf(p: vec3f, base_x: f32, base_z: f32, width: f32, height: f32, sway_phase: f32, t: f32) -> f32 {
    let nh = clamp(p.y / max(height, 0.18), 0.0, 1.6);
    // Natural upward S-curve sway increases with height.
    let sway = (sin(nh * 4.6 - t * 3.1 + sway_phase) * 0.28
        + sin(nh * 8.4 - t * 4.7 + sway_phase * 1.7) * 0.10)
        * smoothstep(0.05, 0.85, nh) * width;
    // Graceful flame taper narrows cleanly into licking flame tips inside the card frame.
    let radius = mix(width, width * 0.04, safe_pow(clamp(nh, 0.0, 1.0), 0.66));
    let dx = p.x - (base_x + sway);
    let dz = (p.z - base_z) * 1.22;
    let radial_d = length(vec2f(dx, dz)) - radius;
    let top_cap = (p.y - height) * 1.05;
    return max(radial_d, top_cap);
}

// Evaluates thin-shell 3D diffusion-flame combustion at world point `p`.
// Returns vec3f(density, temperature, sheet_highlight).
fn sample_diffusion_fire(p: vec3f, t: f32, intensity: f32, fine_w: f32) -> vec3f {
    let reach = mix(0.46, 0.96, safe_pow(intensity, 0.64));
    // Coarse analytic bounding-volume early-out avoids all noise evaluation in empty air.
    if (p.y < 0.0 || p.y > reach * 1.28 + 0.22 || abs(p.x) > 1.32 || abs(p.z) > 0.86) {
        return vec3f(0.0);
    }

    let nh = clamp(p.y / max(reach, 0.18), 0.0, 1.6);

    // Upward turbulent buoyancy convection (accelerating with height).
    let speed = mix(1.85, 3.05, intensity);
    let rise = vec3f(0.0, t * speed, 0.0);

    // Stage 1: Swirling 3D Kelvin-Helmholtz vortex warp bends & tears upper tongues.
    let vp = p * vec3f(1.55, 0.96, 1.55) - rise * 0.66;
    let vx = vortex_fbm(vp) - 0.5;
    let vy = vortex_fbm(vp + vec3f(6.1, 2.7, 9.3)) - 0.5;
    let vz = vortex_fbm(vp + vec3f(12.4, 7.2, 3.9)) - 0.5;
    let curl_gain = (0.24 + 0.86 * smoothstep(0.02, 0.82, nh)) * mix(0.74, 1.12, intensity);
    let q = p + vec3f(vx * 1.12, vy * 0.52, vz * 0.90) * curl_gain;

    // Stage 2: 4-octave fine-scale turbulent combustion sheets & dark entrained air pockets.
    let cp = q * vec3f(2.35, 1.38, 2.35) - rise * 1.14;
    let cn = combustion_noise(cp, fine_w);
    let billow = cn.x;
    let sheet = cn.y;

    // Multi-tongue asymmetric hearth: 4 dancing curling tongues rising naturally from below.
    let w_scale = mix(0.72, 0.96, intensity);
    let d_main = tongue_sdf(q,  0.02,  0.00, 0.44 * w_scale, reach * 1.04, 0.4, t);
    let d_left = tongue_sdf(q, -0.44, -0.10, 0.30 * w_scale, reach * 0.74, 2.3, t * 1.14);
    let d_right = tongue_sdf(q, 0.44,  0.08, 0.26 * w_scale, reach * 0.68, 4.7, t * 0.93);
    let d_whip = tongue_sdf(q, -0.14,  0.14, 0.24 * w_scale, reach * 0.90, 5.9, t * 1.26);

    var d = smin(d_main, d_left, 0.22);
    d = smin(d, d_right, 0.22);
    d = smin(d, d_whip, 0.18);

    // Carve the 3D tongues with turbulent flame sheets & dark negative-space hollows!
    // Taper carving near top so licks narrow into pointed wispy flame tips instead of a boxy curtain.
    let tip_env = 1.0 - smoothstep(0.62, 1.18, nh);
    let carve = (billow - 0.52) * (0.42 + 0.30 * nh) * (0.35 + 0.65 * tip_env)
        + (sheet - 0.48) * (0.30 + 0.24 * nh) * (0.30 + 0.70 * tip_env);
    let sd = d - carve;

    // Thin diffusion-flame shell peaks brightly right along folded combustion fronts!
    let root_lift = smoothstep(0.0, 0.04, p.y);
    let top_fade = 1.0 - smoothstep(0.76, 1.22, nh);
    let shell = exp(-abs(sd) * 7.2);
    // Strict ascending smoothstep edges (W3C WGSL / SPIR-V / DX12 UB-free).
    let inside = 1.0 - smoothstep(-0.22, 0.06, sd);

    // Dark entrained air pockets slice through the upper/outer tongues for authentic photographic transparency.
    let pocket = smoothstep(0.28, 0.76, billow * 0.56 + sheet * 0.44);
    let density = clamp((inside * 0.56 + shell * 0.78) * pocket * root_lift * top_fade, 0.0, 1.0);

    // Authentic flame temperature:
    //   - Lower-mid folded inner sheets reach highest combustion heat
    //   - Upper darting licks and outer veils cool dramatically into rich saturated crimson/cobalt/terracotta
    let hot_core = smoothstep(0.04, 0.22, nh) * (1.0 - smoothstep(0.26, 0.74, nh));
    let sheet2 = sheet * sheet;
    let temp = clamp(
        shell * (0.28 + 0.54 * sheet2)
            + inside * hot_core * (0.26 + 0.44 * sheet2)
            - smoothstep(0.42, 1.05, nh) * 0.34
            - (1.0 - pocket) * 0.28,
        0.0,
        1.0,
    );
    return vec3f(density, temp, shell * sheet);
}

// Crisp physical-pixel calibrated micro-ember sparks drifting upward along sinuous currents.
fn micro_sparks(uv: vec2f, t: f32, intensity: f32, center_x: f32, span_x: f32, aspect: f32) -> vec2f {
    if (!(intensity > 0.22)) {
        return vec2f(0.0);
    }
    let h = 1.0 - uv.y;
    let px = 1.0 / max(burn.height, 64.0);
    let core_r = max(1.15 * px, 0.0038);
    let halo_r = core_r * 2.9;

    var bright = 0.0;
    var heat = 0.0;
    for (var i = 0; i < 9; i = i + 1) {
        let fi = f32(i);
        let speed = 0.26 + 0.22 * fract(sin(fi * 41.7 + 2.3) * 437.5);
        let cycle = t * speed + fi * 0.143;
        let phase = fract(cycle);
        let id = floor(cycle);
        let rnd_x = fract(sin(fi * 91.7 + id * 23.1) * 913.1) - 0.5;
        let drift = (fract(sin(fi * 57.3 + id * 13.7) * 521.7) - 0.5) * 0.20;
        let curl = sin(phase * 9.0 + fi * 2.7 + t * 1.5) * 0.022 * phase;
        let sx = center_x + rnd_x * span_x + drift * phase + curl;
        let sy = 0.10 + phase * 0.86;

        let d = length(vec2f((uv.x - sx) * aspect, h - sy));
        let life = smoothstep(0.04, 0.16, phase) * (1.0 - smoothstep(0.52, 0.96, phase));
        let twinkle = 0.70 + 0.30 * sin(t * 13.0 + fi * 5.1 + id * 3.7);
        let core = exp(-(d * d) / max(core_r * core_r, 1e-6));
        let halo = exp(-(d * d) / max(halo_r * halo_r, 1e-6)) * 0.28;
        let energy = (core + halo) * life * twinkle;
        bright = bright + energy;
        heat = max(heat, energy * (1.0 - 0.32 * phase));
    }
    let scale = smoothstep(0.22, 0.88, intensity);
    return vec2f(clamp(bright, 0.0, 1.4) * scale, clamp(heat, 0.0, 1.0));
}

@fragment fn fragment(in: Vertex) -> @location(0) vec4f {
    let intensity = clamp(burn.intensity, 0.0, 1.0);
    if (!(intensity > 0.001)) {
        return vec4f(0.0);
    }

    let uv = in.uv;
    let h = clamp(1.0 - uv.y, 0.0, 1.0);
    let t = burn.time;
    let min_phys = max(min(burn.width, burn.height), 1.0);
    let aspect = clamp(max(burn.width, 1.0) / max(burn.height, 1.0), 0.1, 16.0);
    // Preserve full fine combustion detail at physical Retina resolution.
    let fine_w = smoothstep(64.0, 180.0, min_phys);

    // Wide card hearth stage gives the multi-tongue 3D fire room to dance on the right side
    // while keeping ALL left KPI text (including "Last active ... 5h: ...") 100% clear!
    let wide_stage = smoothstep(1.85, 2.35, aspect);
    if (uv.x < mix(0.0, 0.46, wide_stage)) {
        return vec4f(0.0);
    }
    let center_x = mix(0.50, 0.78, wide_stage);
    let half_span = mix(0.50, 0.21, wide_stage);
    let sx = (uv.x - center_x) / max(half_span, 0.12);

    // 14-slice thin-shell 3D volumetric raymarch with coarse AABB rejection:
    // Shallow depth chamber [-0.70, +0.70] keeps dark turbulent curls crisp while running
    // comfortably within 60fps even on integrated GPUs.
    let world_x = sx * 1.18;
    let world_y = h * 1.18;
    let ro = vec3f(world_x, world_y - 0.01, -0.70);
    let rd = normalize(vec3f(world_x * 0.08, (world_y - 0.34) * 0.06, 1.0));

    let steps = 14;
    let z_span = 1.40;
    let ds = z_span / f32(steps);

    let is_paper = burn.theme_mode >= 1.5;
    let is_midnight = burn.theme_mode > 0.5 && !is_paper;

    var accum_hdr = vec3f(0.0);
    var transmittance = 1.0;

    for (var i = 0; i < steps; i = i + 1) {
        if (transmittance < 0.03) {
            break;
        }
        let dist = (f32(i) + 0.5) * ds;
        let p = ro + rd * dist;
        if (p.y < 0.0) {
            continue;
        }

        let s = sample_diffusion_fire(p, t, intensity, fine_w);
        let dens = s.x;
        if (dens > 0.010) {
            let local_temp = clamp(s.y * mix(0.56, 1.02, intensity), 0.0, 1.0);
            let hl = s.z;
            var emit_col = theme_fire_hdr(local_temp, burn.theme_mode);

            // Subtle deep violet-cobalt plasma root strictly at the inner core on Midnight.
            if (is_midnight) {
                let root_z = smoothstep(0.50, 1.0, intensity)
                    * smoothstep(0.015, 0.07, p.y)
                    * (1.0 - smoothstep(0.07, 0.19, p.y))
                    * exp(-(p.x * p.x * 2.2 + p.z * p.z * 2.8));
                emit_col = mix(emit_col, vec3f(0.22, 0.14, 1.85), root_z * 0.36);
            }

            // Calibrated optical depth so overlapping flame tongues glow richly without clipping
            // the entire interior into a flat white triangle!
            let sigma_t = mix(1.80, 2.55, intensity);
            let step_alpha = 1.0 - exp(-dens * sigma_t * ds);
            let ribbon_gain = 0.64 + 0.76 * hl;

            accum_hdr = accum_hdr + transmittance * emit_col * step_alpha * ribbon_gain * 0.98;
            transmittance = transmittance * (1.0 - step_alpha * 0.76);
        }
    }

    let vol_opacity = clamp(1.0 - transmittance, 0.0, 1.0);

    // Silky feathered stage boundaries seated cleanly at the card floor with natural right taper.
    let edge_right = smoothstep(0.0, 0.08, 1.0 - uv.x);
    let edge_left = smoothstep(mix(0.0, 0.49, wide_stage), mix(0.10, 0.64, wide_stage), uv.x);
    let edge_top = smoothstep(0.0, 0.14, uv.y);
    let base_feather = smoothstep(0.0, 0.045, h);
    let stage_mask = edge_left * edge_right * edge_top * base_feather;

    // Crisp micro-ember sparks matched to active theme fire palette.
    let sp = micro_sparks(uv, t, intensity, center_x, half_span * 1.40, aspect);
    let spark_mask = smoothstep(mix(0.0, 0.48, wide_stage), mix(0.08, 0.62, wide_stage), uv.x)
        * edge_right
        * edge_top;
    let spark_energy = sp.x * spark_mask;
    let spark_hdr = theme_fire_hdr(clamp(0.72 + 0.28 * sp.y, 0.0, 1.0), burn.theme_mode) * 1.18;

    let total_hdr = accum_hdr + spark_hdr * spark_energy;
    let linear_fire = aces_filmic(total_hdr);

    let fire_alpha = clamp(
        (smoothstep(0.06, 0.82, vol_opacity) * 0.98 + spark_energy * 0.90)
            * stage_mask
            * smoothstep(0.0, 0.08, intensity),
        0.0,
        1.0,
    );

    if (is_paper) {
        // Light Paper (#E3E9F0): crisp frameless ruby-crimson & terracotta-copper sculptural fire
        // with saturated tongues (no pale washout and no rectangular smoky box).
        let clean_vol = smoothstep(0.16, 0.72, vol_opacity);
        let edge_veil = smoothstep(0.16, 0.42, vol_opacity) * (1.0 - smoothstep(0.44, 0.82, vol_opacity));
        let deep_crimson = vec3f(0.36, 0.022, 0.020);
        let rich_terracotta = vec3f(0.76, 0.105, 0.024);
        let sculpted = mix(
            deep_crimson,
            linear_fire * vec3f(1.0, 0.82, 0.60),
            smoothstep(0.20, 0.70, vol_opacity),
        );
        let final_linear = mix(sculpted, rich_terracotta, edge_veil * 0.48);
        let paper_alpha = clamp(
            max(safe_pow(clean_vol, 0.78) * 0.96 * stage_mask, spark_energy * 0.92),
            0.0,
            1.0,
        );
        let col = encode_output(final_linear);
        return vec4f(col * paper_alpha, paper_alpha);
    }

    // Dark themes (Graphite / Midnight): soft natural atmospheric hearth glow matched to theme.
    let hearth_d = length(vec2f(sx * 0.85, (h - 0.22) * 1.32));
    let halo = exp(-(hearth_d * hearth_d) * 4.0)
        * 0.19
        * intensity
        * edge_right
        * edge_top
        * smoothstep(mix(0.0, 0.48, wide_stage), mix(0.10, 0.64, wide_stage), uv.x);
    let halo_tint = select(
        vec3f(0.95, 0.22, 0.020),
        vec3f(0.08, 0.40, 1.18),
        is_midnight,
    );
    let col = encode_output(linear_fire);
    let halo_col = encode_output(halo_tint * halo);
    let out_rgb = clamp(col * fire_alpha + halo_col, vec3f(0.0), vec3f(1.0));
    return vec4f(out_rgb, clamp(max(fire_alpha, halo * 0.58), 0.0, 1.0));
}
