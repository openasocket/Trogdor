// Planckian Blackbody + Zero-Halo renderer for the 2D GPU Navier-Stokes hearth fluid field.
// Reads the advected Rgba16Float scalar texture (r = normalized temp, g = fuel, b = soot).

struct Burn {
    time: f32,
    intensity: f32,
    width: f32,
    height: f32,
    theme_mode: f32,
    is_srgb: f32,
    scale_factor: f32,
    full_stage: f32, // 0.0 = auto wide-stage right hearth (Usage card), 1.0 = full width (Settings preview)
}

@group(0) @binding(0) var<uniform> burn: Burn;
@group(0) @binding(1) var fluid_tex: texture_2d<f32>;
@group(0) @binding(2) var fluid_sampler: sampler;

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

fn safe_pow(x: f32, e: f32) -> f32 {
    return select(0.0, pow(max(x, 1e-6), e), x > 0.0);
}

fn safe_pow3(v: vec3f, e: f32) -> vec3f {
    return vec3f(safe_pow(v.x, e), safe_pow(v.y, e), safe_pow(v.z, e));
}

// Physically-based Planckian locus CIE chromaticity -> XYZ -> linear sRGB * Stefan-Boltzmann T^4
// calibrated so ACES preserves rich cherry -> crimson -> molten orange -> gold -> white-gold core.
fn planck_blackbody_hdr(temp_norm: f32) -> vec3f {
    let t_k = clamp(temp_norm * 2050.0, 1.0, 3600.0);
    let cx = (0.860117757 + 1.54118254e-4 * t_k + 1.28641212e-7 * t_k * t_k)
        / (1.0 + 8.42420235e-4 * t_k + 7.08145163e-7 * t_k * t_k);
    let cy = (0.317398726 + 4.22806245e-5 * t_k + 4.20481691e-8 * t_k * t_k)
        / (1.0 - 2.89741816e-5 * t_k + 1.61456053e-7 * t_k * t_k);

    let d = max(2.0 * cx - 8.0 * cy + 4.0, 1e-4);
    let xyz = vec3f(3.0 * cx / d, 2.0 * cy / d, 1.0 - (3.0 * cx + 2.0 * cy) / d);
    let xy_norm = vec3f(xyz.x / max(xyz.y, 1e-4), 1.0, xyz.z / max(xyz.y, 1e-4));

    // WGSL mat3x3 is column-major.
    let rgb = mat3x3<f32>(
        vec3f( 3.2406, -0.9689,  0.0557),
        vec3f(-1.5372,  1.8758, -0.2040),
        vec3f(-0.4986,  0.0415,  1.0570),
    ) * xy_norm;

    // Stefan-Boltzmann T^4 thermal radiance scaling (keeps mid-flame saturated orange/red!).
    let lum = safe_pow(t_k * 0.000375, 4.0);
    return max(rgb, vec3f(0.0)) * lum;
}

fn theme_blackbody_hdr(temp_norm: f32, theme_mode: f32) -> vec3f {
    let t = clamp(temp_norm, 0.0, 1.45);

    if (theme_mode > 0.5 && theme_mode < 1.5) {
        // Midnight — high-energy plasma blue-shifted blackbody (rich indigo -> cobalt -> sapphire -> cyan -> ice-white core).
        let lum = safe_pow(t * 0.86, 3.6);
        let c0 = vec3f(0.03, 0.09, 0.65);
        let c1 = vec3f(0.05, 0.28, 1.38);
        let c2 = vec3f(0.10, 0.68, 2.05);
        let c3 = vec3f(0.42, 1.28, 2.55);
        let c4 = vec3f(1.85, 2.55, 3.10);
        var col = mix(c0, c1, smoothstep(0.20, 0.48, t));
        col = mix(col, c2, smoothstep(0.46, 0.78, t));
        col = mix(col, c3, smoothstep(0.76, 1.08, t));
        col = mix(col, c4, smoothstep(1.06, 1.40, t));
        return col * max(lum, 0.05);
    }

    if (theme_mode >= 1.5 && theme_mode < 2.5) {
        // Paper — sculptural studio blackbody with rich dark cherry curls -> crimson -> fiery orange -> gold -> cream.
        let lum = safe_pow(t * 0.96, 3.1);
        let c0 = vec3f(0.16, 0.008, 0.010);
        let c1 = vec3f(0.68, 0.032, 0.008);
        let c2 = vec3f(1.55, 0.240, 0.012);
        let c3 = vec3f(2.65, 0.920, 0.085);
        let c4 = vec3f(3.60, 2.550, 1.150);
        var col = mix(c0, c1, smoothstep(0.18, 0.44, t));
        col = mix(col, c2, smoothstep(0.42, 0.72, t));
        col = mix(col, c3, smoothstep(0.70, 1.02, t));
        col = mix(col, c4, smoothstep(1.00, 1.38, t));
        return col * max(lum, 0.14);
    }

    if (theme_mode >= 2.5 && theme_mode < 3.5) {
        // Dre-Synth — cyber-plasma hearth (deep violet -> hot magenta -> electric cyan -> neon mint -> white-cyan core).
        let lum = safe_pow(t * 0.88, 3.4);
        let c0 = vec3f(0.42, 0.02, 0.55);
        let c1 = vec3f(1.48, 0.06, 1.18);
        let c2 = vec3f(0.22, 1.15, 1.85);
        let c3 = vec3f(0.06, 2.35, 1.72);
        let c4 = vec3f(1.75, 3.15, 2.80);
        var col = mix(c0, c1, smoothstep(0.18, 0.46, t));
        col = mix(col, c2, smoothstep(0.44, 0.76, t));
        col = mix(col, c3, smoothstep(0.74, 1.08, t));
        col = mix(col, c4, smoothstep(1.06, 1.40, t));
        return col * max(lum, 0.05);
    }

    if (theme_mode >= 3.5) {
        // Pedurple — royal ultraviolet plasma (indigo-plum -> Twitch #9146FF -> bright violet -> orchid -> lavender-white core).
        let lum = safe_pow(t * 0.88, 3.4);
        let c0 = vec3f(0.18, 0.02, 0.62);
        let c1 = vec3f(0.62, 0.12, 1.65);
        let c2 = vec3f(1.08, 0.42, 2.30);
        let c3 = vec3f(1.78, 1.02, 2.75);
        let c4 = vec3f(2.65, 2.15, 3.25);
        var col = mix(c0, c1, smoothstep(0.18, 0.46, t));
        col = mix(col, c2, smoothstep(0.44, 0.76, t));
        col = mix(col, c3, smoothstep(0.74, 1.08, t));
        col = mix(col, c4, smoothstep(1.06, 1.40, t));
        return col * max(lum, 0.05);
    }

    // Graphite — pure physical Planckian blackbody hearth fire!
    return planck_blackbody_hdr(t);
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

// Crisp 1-2px ember sparks drifting upward out of the active tongues.
fn micro_sparks(uv: vec2f, t: f32, intensity: f32, x_min: f32, x_max: f32, aspect: f32) -> vec2f {
    if (!(intensity > 0.25)) {
        return vec2f(0.0);
    }
    let h = 1.0 - uv.y;
    let px = 1.0 / max(burn.height, 64.0);
    let core_r = max(1.05 * px, 0.0032);
    let center_x = 0.5 * (x_min + x_max);
    let span_x = max(x_max - x_min, 0.1) * 0.72;

    var bright = 0.0;
    var heat = 0.0;
    for (var i = 0; i < 8; i = i + 1) {
        let fi = f32(i);
        let speed = 0.30 + 0.24 * fract(sin(fi * 41.7 + 2.3) * 437.5);
        let cycle = t * speed + fi * 0.157;
        let phase = fract(cycle);
        let id = floor(cycle);
        let rnd_x = fract(sin(fi * 91.7 + id * 23.1) * 913.1) - 0.5;
        let drift = (fract(sin(fi * 57.3 + id * 13.7) * 521.7) - 0.5) * 0.14;
        let curl = sin(phase * 10.0 + fi * 2.7 + t * 1.8) * 0.018 * phase;
        let sx = center_x + rnd_x * span_x + drift * phase + curl;
        let sy = 0.14 + phase * 0.82;

        let d = length(vec2f((uv.x - sx) * aspect, h - sy));
        let life = smoothstep(0.05, 0.18, phase) * (1.0 - smoothstep(0.55, 0.96, phase));
        let twinkle = 0.72 + 0.28 * sin(t * 14.0 + fi * 5.1 + id * 3.7);
        let core = exp(-(d * d) / max(core_r * core_r, 1e-6));
        let energy = core * life * twinkle;
        bright = bright + energy;
        heat = max(heat, energy * (1.15 - 0.35 * phase));
    }
    let scale = smoothstep(0.25, 0.85, intensity);
    return vec2f(clamp(bright, 0.0, 1.2) * scale, clamp(heat, 0.0, 1.3));
}

@fragment fn fragment(in: Vertex) -> @location(0) vec4f {
    let intensity = clamp(burn.intensity, 0.0, 1.0);
    let aspect = clamp(max(burn.width, 1.0) / max(burn.height, 1.0), 0.1, 16.0);

    // Wide Usage pace card keeps left 50% strictly clear for KPI text (INV-FIRE-07).
    let auto_wide = smoothstep(1.75, 2.25, aspect) * (1.0 - burn.full_stage);
    let x_min = mix(0.0, 0.50, auto_wide);
    let x_max = mix(1.0, 0.99, auto_wide);

    // Sample unconditionally for uniform control flow (WGSL textureSample rule!).
    let sim_u = clamp((in.uv.x - x_min) / max(x_max - x_min, 0.12), 0.0, 1.0);
    let sim_v = clamp(1.0 - in.uv.y, 0.0, 1.0); // sim y=0 is floor, y=1 is top!
    let s = textureSample(fluid_tex, fluid_sampler, vec2f(sim_u, sim_v));

    if (!(intensity > 0.001) || in.uv.x < x_min || in.uv.x > x_max) {
        return vec4f(0.0);
    }

    let temp = max(s.x, 0.0);
    let fuel = max(s.y, 0.0);

    // Sharp physical combustion boundary: tanh(8 * fuel) + crisp temperature threshold => ZERO watery halo!
    let eff_temp = temp + fuel * 0.22;
    let fuel_vis = (exp(6.0 * fuel) - exp(-6.0 * fuel)) / (exp(6.0 * fuel) + exp(-6.0 * fuel));
    let thermal_vis = smoothstep(0.18, 0.42, eff_temp);
    let flame_vis = max(thermal_vis, fuel_vis * smoothstep(0.12, 0.30, temp));

    // Cleanly feathered stage edges so tongues never clip harshly at card frame.
    let edge_l = smoothstep(x_min, x_min + mix(0.05, 0.07, auto_wide), in.uv.x);
    let edge_r = smoothstep(0.0, 0.04, x_max - in.uv.x);
    let edge_t = smoothstep(0.0, 0.09, in.uv.y);
    let edge_b = smoothstep(0.0, 0.03, 1.0 - in.uv.y);
    let stage_mask = edge_l * edge_r * edge_t * edge_b * smoothstep(0.0, 0.06, intensity);

    let sp = micro_sparks(in.uv, burn.time, intensity, x_min, x_max, aspect);
    let spark_e = sp.x * edge_l * edge_r * edge_t;

    let fire_alpha = clamp(max(flame_vis * 0.98 * stage_mask, spark_e * 0.95), 0.0, 1.0);
    if (fire_alpha <= 0.003) {
        return vec4f(0.0);
    }

    var hdr = theme_blackbody_hdr(eff_temp, burn.theme_mode) * flame_vis;
    if (spark_e > 0.01) {
        hdr = hdr + theme_blackbody_hdr(0.95 + 0.35 * sp.y, burn.theme_mode) * spark_e * 1.4;
    }

    let linear_rgb = aces_filmic(hdr);
    let encoded = encode_output(linear_rgb);
    return vec4f(encoded * fire_alpha, fire_alpha);
}
