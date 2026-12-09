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
    full_stage: f32, // 0.0 = auto wide-stage right hearth (Usage card), 1.0 = full width (Settings/Fullscreen)
    wind_x: f32,     // 3D airflow +x right / -x left (scaled by breeze strength)
    wind_y: f32,     // 3D airflow +y up / -y down
    wind_z: f32,     // 3D airflow +z toward viewer / -z away into depth
    fullscreen_mode: f32, // 1.0 = fullscreen high-detail 3D volumetric hearth
    streak_tier: f32,     // 0.0 = standard, 1.0 = 7d Embers, 2.0 = 30d Golden Core, 3.0 = 100d Dragon Breath
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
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

fn hash21(q: vec2f) -> f32 {
    var p3 = fract(vec3f(q.x, q.y, q.x) * 0.1031);
    p3 = p3 + dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn value_noise(q: vec2f) -> f32 {
    let i = floor(q);
    let f = fract(q);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash21(i + vec2f(0.0, 0.0));
    let b = hash21(i + vec2f(1.0, 0.0));
    let c = hash21(i + vec2f(0.0, 1.0));
    let d = hash21(i + vec2f(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

// Crisp 1-3px 3D ember sparks drifting along the 3D wind vector (growing as they fly toward viewer,
// shrinking as they blow away into depth).
fn micro_sparks(uv: vec2f, t: f32, intensity: f32, x_min: f32, x_max: f32, aspect: f32) -> vec2f {
    if (!(intensity > 0.18)) {
        return vec2f(0.0);
    }
    let h = 1.0 - uv.y;
    let is_fs = burn.fullscreen_mode > 0.5;
    let px = 1.0 / max(burn.height, 64.0);
    let base_r = max(select(1.05, 1.55, is_fs) * px, select(0.0032, 0.0024, is_fs));
    let center_x = 0.5 * (x_min + x_max) - burn.wind_x * 0.06 * (x_max - x_min);
    let span_x = max(x_max - x_min, 0.1) * select(0.72, 0.62, is_fs);
    let spark_count = select(8, 14, is_fs);

    var bright = 0.0;
    var heat = 0.0;
    for (var i = 0; i < 14; i = i + 1) {
        if (i >= spark_count) {
            break;
        }
        let fi = f32(i);
        let speed = (0.28 + 0.24 * fract(sin(fi * 41.7 + 2.3) * 437.5)) * (1.0 + burn.wind_y * 0.35);
        let cycle = t * max(speed, 0.10) + fi * 0.157;
        let phase = fract(cycle);
        let id = floor(cycle);
        let rnd_x = fract(sin(fi * 91.7 + id * 23.1) * 913.1) - 0.5;
        let drift = (fract(sin(fi * 57.3 + id * 13.7) * 521.7) - 0.5) * 0.14;
        let wind_drift = burn.wind_x * (x_max - x_min) * phase * 0.44;
        let curl = sin(phase * 10.0 + fi * 2.7 + t * 1.8) * 0.018 * phase;

        // 3D perspective depth progression along wind_z (+z grows & spreads toward viewer; -z shrinks away).
        let z_depth = clamp(1.0 + burn.wind_z * phase * 0.85, 0.42, 1.85);
        let sx = center_x + (rnd_x * span_x + drift * phase + curl) * z_depth + wind_drift;
        let sy = clamp(0.12 + phase * (0.84 + burn.wind_y * 0.12), 0.02, 0.98);

        let core_r = base_r * z_depth;
        let d = length(vec2f((uv.x - sx) * aspect, h - sy));
        let life = smoothstep(0.05, 0.18, phase) * (1.0 - smoothstep(0.55, 0.96, phase));
        let twinkle = 0.72 + 0.28 * sin(t * 14.0 + fi * 5.1 + id * 3.7);
        let core = exp(-(d * d) / max(core_r * core_r, 1e-6));
        let depth_glow = clamp(0.65 + 0.45 * z_depth, 0.38, 1.35);
        let energy = core * life * twinkle * depth_glow;
        bright = bright + energy;
        heat = max(heat, energy * (1.15 - 0.35 * phase));
    }
    let scale = smoothstep(0.18, 0.80, intensity);
    return vec2f(clamp(bright, 0.0, 1.25) * scale, clamp(heat, 0.0, 1.35));
}

// Theme-matched incandescent inner-core highlight for 30d+ Golden Core streak tier.
fn streak_core_tint(theme_mode: f32) -> vec3f {
    if (theme_mode > 0.5 && theme_mode < 1.5) {
        // Midnight — radiant ice-cyan plasma core.
        return vec3f(0.92, 2.30, 3.45);
    }
    if (theme_mode >= 1.5 && theme_mode < 2.5) {
        // Paper — sculptural burnished amber-gold core (restrained for light surface contrast).
        return vec3f(2.70, 1.60, 0.34);
    }
    if (theme_mode >= 2.5 && theme_mode < 3.5) {
        // Dre-Synth — luminous cyber-mint core.
        return vec3f(1.30, 3.25, 2.60);
    }
    if (theme_mode >= 3.5) {
        // Pedurple — radiant ultraviolet-lavender starlight core.
        return vec3f(2.40, 1.65, 3.40);
    }
    // Graphite — molten gold-white hearth core.
    return vec3f(3.30, 2.25, 0.68);
}

// Deterministic streak micro-ember motes (tier >= 1: 7d Embers) and soaring twin-plume spark arcs
// (tier >= 3: 100d Dragon Breath). Pure function of (uv, t, intensity, tier) for frozen determinism.
fn streak_embers(
    uv: vec2f,
    t: f32,
    intensity: f32,
    x_min: f32,
    x_max: f32,
    aspect: f32,
    tier: f32,
) -> vec2f {
    if (tier < 0.5 || !(intensity > 0.08)) {
        return vec2f(0.0);
    }
    let h = 1.0 - uv.y;
    let is_fs = burn.fullscreen_mode > 0.5;
    let px = 1.0 / max(burn.height, 64.0);
    let stage_w = max(x_max - x_min, 0.1);
    let center_x = 0.5 * (x_min + x_max) - burn.wind_x * 0.05 * stage_w;
    let span_x = stage_w * select(0.76, 0.68, is_fs);

    // Tier >= 1 (7d Embers): crisp subtle micro-ember motes drifting gently above the flame bed.
    let mote_r = max(select(0.88, 1.28, is_fs) * px, select(0.0023, 0.0018, is_fs));
    let mote_count = select(10, 16, is_fs);
    var bright = 0.0;
    var heat = 0.0;
    for (var i = 0; i < 16; i = i + 1) {
        if (i >= mote_count) {
            break;
        }
        let fi = f32(i);
        let seed_a = hash21(vec2f(fi * 1.73 + 3.1, 11.7));
        let speed = (0.16 + 0.17 * seed_a) * (1.0 + burn.wind_y * 0.28);
        let cycle = t * max(speed, 0.08) + fi * 0.213 + seed_a * 0.41;
        let phase = fract(cycle);
        let id = floor(cycle);

        let rnd_x = hash21(vec2f(fi * 7.13 + 0.5, id * 3.71 + 1.9)) - 0.5;
        let drift = (hash21(vec2f(fi * 4.91 + 2.3, id * 6.17 + 0.7)) - 0.5) * 0.12;
        let wind_drift = burn.wind_x * stage_w * phase * 0.36;
        let sway = sin(phase * 8.5 + fi * 3.1 + t * 1.35) * 0.014 * stage_w * phase;

        let z_depth = clamp(1.0 + burn.wind_z * phase * 0.70, 0.48, 1.68);
        let sx = center_x + (rnd_x * span_x + drift * stage_w * phase + sway) * z_depth + wind_drift;
        let sy = clamp(0.16 + phase * (0.78 + burn.wind_y * 0.10), 0.04, 0.97);

        let r = mote_r * (0.78 + 0.42 * hash21(vec2f(fi + 9.2, id + 2.1))) * z_depth;
        let d = length(vec2f((uv.x - sx) * aspect, h - sy));
        let life = smoothstep(0.06, 0.22, phase) * (1.0 - smoothstep(0.58, 0.96, phase));
        let twinkle = 0.68 + 0.32 * sin(t * 11.0 + fi * 6.3 + id * 4.1);
        let core = exp(-(d * d) / max(r * r, 1e-6));
        let energy = core * life * twinkle * 0.72;
        bright = bright + energy;
        heat = max(heat, energy * (1.08 - 0.32 * phase));
    }

    // Tier >= 3 (100d Dragon Breath): extra soaring spark arcs rising from twin flame plumes.
    if (tier >= 2.5) {
        let arc_r = max(select(1.00, 1.42, is_fs) * px, select(0.0026, 0.0020, is_fs));
        let arc_count = select(6, 10, is_fs);
        for (var j = 0; j < 10; j = j + 1) {
            if (j >= arc_count) {
                break;
            }
            let fj = f32(j);
            let side = select(-1.0, 1.0, (j % 2) == 0);
            let seed_b = hash21(vec2f(fj * 2.91 + 19.3, 5.7));
            let speed = (0.34 + 0.22 * seed_b) * (1.0 + burn.wind_y * 0.35);
            let cycle = t * max(speed, 0.12) + fj * 0.191 + 0.37;
            let phase = fract(cycle);
            let id = floor(cycle);

            let spread = 0.10 + 0.14 * hash21(vec2f(fj * 5.3 + 1.1, id * 4.7 + 2.9));
            let launch_x = side * (0.08 + 0.08 * seed_b) * stage_w;
            let arc_out = side * spread * stage_w * (phase * (1.35 - 0.55 * phase));
            let wind_drift = burn.wind_x * stage_w * phase * 0.42;
            let z_depth = clamp(1.0 + burn.wind_z * phase * 0.78, 0.46, 1.75);

            let sx = center_x + (launch_x + arc_out) * z_depth + wind_drift;
            let sy = clamp(0.14 + (phase * (1.15 - 0.22 * phase)) * (0.80 + burn.wind_y * 0.10), 0.04, 0.97);

            // Crisp spark head + subtle short trailing wake along the arc.
            let prev_p = max(phase - 0.032, 0.0);
            let prev_out = side * spread * stage_w * (prev_p * (1.35 - 0.55 * prev_p));
            let tx = center_x + (launch_x + prev_out) * z_depth + burn.wind_x * stage_w * prev_p * 0.42;
            let ty = clamp(0.14 + (prev_p * (1.15 - 0.22 * prev_p)) * (0.80 + burn.wind_y * 0.10), 0.04, 0.97);

            let r = arc_r * z_depth;
            let d_head = length(vec2f((uv.x - sx) * aspect, h - sy));
            let d_tail = length(vec2f((uv.x - tx) * aspect, h - ty));
            let life = smoothstep(0.04, 0.16, phase) * (1.0 - smoothstep(0.60, 0.95, phase));
            let twinkle = 0.76 + 0.24 * sin(t * 16.0 + fj * 4.7 + id * 2.9);
            let head = exp(-(d_head * d_head) / max(r * r, 1e-6));
            let tail = exp(-(d_tail * d_tail) / max((r * 1.35) * (r * 1.35), 1e-6)) * 0.36;
            let energy = (head + tail) * life * twinkle * 0.80;
            bright = bright + energy;
            heat = max(heat, energy * (1.28 - 0.28 * phase));
        }
    }

    let scale = smoothstep(0.08, 0.72, intensity);
    return vec2f(clamp(bright, 0.0, 1.15) * scale, clamp(heat, 0.0, 1.35));
}

@fragment fn fragment(in: Vertex) -> @location(0) vec4f {
    let intensity = clamp(burn.intensity, 0.0, 1.0);
    let aspect = clamp(max(burn.width, 1.0) / max(burn.height, 1.0), 0.1, 16.0);
    let is_fs = burn.fullscreen_mode > 0.5;

    // Wide Usage pace card keeps left 50% strictly clear for KPI text (INV-FIRE-07).
    let auto_wide = smoothstep(1.75, 2.25, aspect) * (1.0 - burn.full_stage);
    let x_min = mix(0.0, 0.50, auto_wide);
    let x_max = mix(1.0, 0.99, auto_wide);

    let base_u = clamp((in.uv.x - x_min) / max(x_max - x_min, 0.12), 0.0, 1.0);
    let base_v = clamp(1.0 - in.uv.y, 0.0, 1.0); // sim y=0 is floor, y=1 is top!

    // True 3D depth-lean perspective projection driven by wind_z:
    //   +wind_z (blowing toward viewer): upper flames loom wider/closer toward camera.
    //   -wind_z (blowing away from viewer): upper flames converge narrower into depth.
    let height_curve = safe_pow(base_v, 1.25);
    let z_lean = burn.wind_z * height_curve * select(0.32, 0.44, is_fs);
    let persp = clamp(1.0 / (1.0 - z_lean * 0.62), 0.68, 1.48);
    let anchor_u = clamp(0.5 - burn.wind_x * 0.07, 0.36, 0.64);
    let sim_u = clamp(anchor_u + (base_u - anchor_u) / persp, 0.0, 1.0);
    let sim_v = clamp(base_v * (1.0 - z_lean * 0.14), 0.0, 1.0);

    // 3-slice volumetric parallax taps (sampled unconditionally for WGSL uniform control flow).
    let s_core = textureSample(fluid_tex, fluid_sampler, vec2f(sim_u, sim_v));
    let parallax_u = (burn.wind_x * 0.022 + (base_u - anchor_u) * burn.wind_z * 0.045) * height_curve;
    let parallax_v = (0.016 + abs(burn.wind_z) * 0.018) * height_curve;
    let s_back = textureSample(
        fluid_tex,
        fluid_sampler,
        vec2f(clamp(sim_u - parallax_u, 0.0, 1.0), clamp(sim_v + parallax_v, 0.0, 1.0)),
    );
    let s_front = textureSample(
        fluid_tex,
        fluid_sampler,
        vec2f(clamp(sim_u + parallax_u * 0.85, 0.0, 1.0), clamp(sim_v - parallax_v * 0.65, 0.0, 1.0)),
    );

    if (!(intensity > 0.001) || in.uv.x < x_min || in.uv.x > x_max) {
        return vec4f(0.0);
    }

    // Blend 3D volumetric slices: stronger parallax depth layering when wind_z or fullscreen is active.
    let depth_mix = clamp(select(0.18, 0.42, is_fs) + abs(burn.wind_z) * 0.28, 0.0, 0.62);
    let front_weight = clamp(0.36 + burn.wind_z * 0.24, 0.14, 0.64);
    let back_weight = 1.0 - front_weight;
    let slice_temp = s_front.x * front_weight + s_back.x * back_weight;
    let slice_fuel = s_front.y * front_weight + s_back.y * back_weight;
    var temp = max(mix(s_core.x, max(s_core.x, slice_temp * 0.94), depth_mix), 0.0);
    var fuel = max(mix(s_core.y, slice_fuel, depth_mix * 0.7), 0.0);

    // Fullscreen high-frequency procedural thermal edge detail keeps 256x144 razor-crisp at 4K/5K!
    if (is_fs && temp > 0.08) {
        let adv_uv = vec2f(
            sim_u * 26.0 - burn.time * burn.wind_x * 2.2,
            sim_v * 18.0 - burn.time * (3.6 + burn.wind_y * 0.9),
        );
        let fine = value_noise(adv_uv) * 0.62 + value_noise(adv_uv * 2.13 + vec2f(7.3, 4.1)) * 0.38;
        let edge_band = smoothstep(0.08, 0.34, temp) * (1.0 - smoothstep(0.52, 0.95, temp));
        temp = max(temp + (fine - 0.5) * 0.14 * edge_band, 0.0);
    }

    // Subtle 3D depth shading: blowing toward viewer brightens forward incandescent face;
    // blowing away deepens the receding crimson/amber tips.
    let depth_radiance = clamp(1.0 + burn.wind_z * 0.14 * height_curve, 0.82, 1.18);

    // Sharp physical combustion boundary: tanh(6 * fuel) + crisp temperature threshold => ZERO watery halo!
    let eff_temp = (temp + fuel * 0.22) * depth_radiance;
    let fuel_vis = (exp(6.0 * fuel) - exp(-6.0 * fuel)) / (exp(6.0 * fuel) + exp(-6.0 * fuel));
    let thermal_vis = smoothstep(0.18, 0.42, eff_temp);
    let flame_vis = max(thermal_vis, fuel_vis * smoothstep(0.12, 0.30, temp));

    // Cleanly feathered stage edges so tongues never clip harshly at card frame.
    let edge_l = smoothstep(x_min, x_min + mix(0.04, 0.07, auto_wide), in.uv.x);
    let edge_r = smoothstep(0.0, 0.04, x_max - in.uv.x);
    let edge_t = smoothstep(0.0, 0.09, in.uv.y);
    let edge_b = smoothstep(0.0, select(0.03, 0.015, is_fs), 1.0 - in.uv.y);
    let stage_mask = edge_l * edge_r * edge_t * edge_b * smoothstep(0.0, 0.06, intensity);

    let sp = micro_sparks(in.uv, burn.time, intensity, x_min, x_max, aspect);
    let spark_e = sp.x * edge_l * edge_r * edge_t;

    let streak_tier = clamp(burn.streak_tier, 0.0, 3.0);
    let is_paper = burn.theme_mode >= 1.5 && burn.theme_mode < 2.5;
    var streak_ember_e = 0.0;
    var streak_ember_heat = 0.0;
    if (streak_tier >= 0.5) {
        let em = streak_embers(in.uv, burn.time, intensity, x_min, x_max, aspect, streak_tier);
        streak_ember_e = em.x * edge_l * edge_r * edge_t;
        streak_ember_heat = em.y;
    }

    let fire_alpha = clamp(
        max(
            max(flame_vis * 0.98 * stage_mask, spark_e * 0.95),
            streak_ember_e * select(0.88, 0.72, is_paper),
        ),
        0.0,
        1.0,
    );
    if (fire_alpha <= 0.003) {
        return vec4f(0.0);
    }

    var hdr = theme_blackbody_hdr(eff_temp, burn.theme_mode) * flame_vis;
    if (streak_tier >= 1.5) {
        // Tier 2+ (30d Golden Core): richer incandescent inner core tongue matched to theme palette.
        let core_mask = smoothstep(0.56, 1.02, eff_temp)
            * (1.0 - smoothstep(0.52, 0.90, base_v))
            * flame_vis
            * stage_mask;
        let core_pulse = 0.90 + 0.10 * sin(burn.time * 2.4 + sim_u * 4.2);
        let core_gain = select(0.46, 0.24, is_paper) * smoothstep(0.08, 0.65, intensity);
        hdr = hdr + streak_core_tint(burn.theme_mode) * core_mask * core_pulse * core_gain;
    }
    if (streak_tier >= 2.5) {
        // Tier 3 (100d Dragon Breath): subtle twin-plume harmonic shimmer inside active flame body.
        let u_rel = base_u - anchor_u;
        let lobe_d = (abs(u_rel) - 0.16) / 0.14;
        let twin_lobe = exp(-(lobe_d * lobe_d))
            * smoothstep(0.10, 0.34, base_v)
            * (1.0 - smoothstep(0.68, 0.96, base_v));
        let shimmer_wave = 0.5
            + 0.5 * sin(base_v * 18.0 - burn.time * 5.2 + abs(u_rel) * 14.0)
                * cos(u_rel * 16.0 + burn.time * 2.1);
        let plume_shimmer = twin_lobe * shimmer_wave * flame_vis * stage_mask
            * smoothstep(0.10, 0.70, intensity);
        hdr = hdr
            + theme_blackbody_hdr(min(eff_temp + 0.28, 1.42), burn.theme_mode)
                * plume_shimmer
                * select(0.42, 0.22, is_paper);
    }
    if (spark_e > 0.01) {
        hdr = hdr + theme_blackbody_hdr(0.95 + 0.35 * sp.y, burn.theme_mode) * spark_e * 1.4;
    }
    if (streak_ember_e > 0.01) {
        hdr = hdr
            + theme_blackbody_hdr(0.88 + 0.36 * streak_ember_heat, burn.theme_mode)
                * streak_ember_e
                * select(1.25, 0.92, is_paper);
    }

    let linear_rgb = aces_filmic(hdr);
    let encoded = encode_output(linear_rgb);
    return vec4f(encoded * fire_alpha, fire_alpha);
}
