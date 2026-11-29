struct Burn {
    time: f32,
    intensity: f32,
    width: f32,
    height: f32,
    theme_mode: f32,
    is_srgb: f32,
    _pad0: f32,
    _pad1: f32,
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

// Smooth C2 quintic 2D gradient noise (zero grid or pixelation artifacts).
fn hash2(p: vec2f) -> vec2f {
    let q = vec2f(
        dot(p, vec2f(127.1, 311.7)),
        dot(p, vec2f(269.5, 183.3)),
    );
    let h = fract(sin(q) * 43758.5453123);
    let angle = h.x * 6.28318530718;
    return vec2f(cos(angle), sin(angle));
}

fn grad_noise(p: vec2f) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);

    let a = dot(hash2(i + vec2f(0.0, 0.0)), f - vec2f(0.0, 0.0));
    let b = dot(hash2(i + vec2f(1.0, 0.0)), f - vec2f(1.0, 0.0));
    let c = dot(hash2(i + vec2f(0.0, 1.0)), f - vec2f(0.0, 1.0));
    let d = dot(hash2(i + vec2f(1.0, 1.0)), f - vec2f(1.0, 1.0));

    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y) * 0.5 + 0.5;
}

// Strictly band-limited 2-octave smooth potential for laminar curl advection.
fn fbm2(p_in: vec2f) -> f32 {
    let rot = mat2x2<f32>(0.80, -0.60, 0.60, 0.80);
    let n0 = grad_noise(p_in);
    let n1 = grad_noise(rot * (p_in * 1.92) + vec2f(11.3, 7.1));
    return n0 * 0.68 + n1 * 0.32;
}

// Smooth 3-octave Nyquist-safe buoyancy field (high octave damped on small viewports
// so flames stay silky and photographic with zero sub-pixel static).
fn smooth_fbm3(p_in: vec2f, detail_damp: f32) -> f32 {
    let rot = mat2x2<f32>(0.80, -0.60, 0.60, 0.80);
    let n0 = grad_noise(p_in);
    let p1 = rot * (p_in * 1.88) + vec2f(11.3, 7.1);
    let n1 = grad_noise(p1);
    let p2 = rot * (p1 * 1.84) + vec2f(7.9, 13.7);
    let n2 = grad_noise(p2);
    let w2 = 0.16 * detail_damp;
    let total = 0.56 + 0.28 + w2;
    return (n0 * 0.56 + n1 * 0.28 + n2 * w2) / total;
}

// C-infinity soft-creased laminar ribbon fold: smooth glowing flame curtains without
// harsh C0 abs() spikes that cause aliasing/pixelation.
fn soft_ribbons(p_in: vec2f, detail_damp: f32) -> f32 {
    let rot = mat2x2<f32>(0.80, -0.60, 0.60, 0.80);
    var p = p_in;
    var val = 0.0;
    var norm = 0.0;

    let amps = array<f32, 3>(0.58, 0.30, 0.12 * detail_damp);
    for (var i = 0; i < 3; i = i + 1) {
        let centered = grad_noise(p) * 2.0 - 1.0;
        let ridge = clamp(1.0 - sqrt(centered * centered + 0.075), 0.0, 1.0);
        let smooth_r = ridge * ridge * (3.0 - 2.0 * ridge);
        val = val + amps[i] * smooth_r;
        norm = norm + amps[i];
        p = rot * (p * 1.86) + vec2f(9.1, 12.3);
    }
    return val / max(norm, 1e-4);
}

// Divergence-free smooth curl velocity for authentic rising buoyancy S-curves.
fn curl_vel(p: vec2f) -> vec2f {
    let eps = 0.12;
    let n_x1 = fbm2(p + vec2f(eps, 0.0));
    let n_x0 = fbm2(p - vec2f(eps, 0.0));
    let n_y1 = fbm2(p + vec2f(0.0, eps));
    let n_y0 = fbm2(p - vec2f(0.0, eps));
    let dndy = (n_y1 - n_y0) / (2.0 * eps);
    let dndx = (n_x1 - n_x0) / (2.0 * eps);
    return vec2f(dndy, -dndx);
}

// Polynomial smooth-max blends overlapping fire tongues into one continuous fluid volume.
fn smax(a: f32, b: f32, k: f32) -> f32 {
    let h = clamp(0.5 + 0.5 * (b - a) / max(k, 1e-4), 0.0, 1.0);
    return mix(a, b, h) + k * h * (1.0 - h);
}

// Theme-matched linear-HDR volumetric fire palettes:
//   0 = Graphite : classic warm ember hearth (crimson -> molten orange -> gold -> cream)
//   1 = Midnight : electric sapphire-cyan plasma fire matching #9CBFFF / #0D1424
//   2 = Paper    : studio copper-vermilion flame matching #A43D12 on bright #E3E9F0
fn theme_fire_hdr(temp: f32, theme_mode: f32) -> vec3f {
    let t = clamp(temp, 0.0, 1.0);

    if (theme_mode > 0.5 && theme_mode < 1.5) {
        // Midnight sapphire plasma fire
        let c0 = vec3f(0.014, 0.032, 0.140);
        let c1 = vec3f(0.055, 0.210, 0.860);
        let c2 = vec3f(0.160, 0.620, 1.880);
        let c3 = vec3f(0.660, 1.620, 2.750);
        let c4 = vec3f(2.200, 2.950, 3.600);
        var col = mix(c0, c1, smoothstep(0.04, 0.30, t));
        col = mix(col, c2, smoothstep(0.28, 0.60, t));
        col = mix(col, c3, smoothstep(0.58, 0.84, t));
        col = mix(col, c4, smoothstep(0.84, 1.00, t));
        return col;
    }

    if (theme_mode >= 1.5) {
        // Paper copper-vermilion studio flame
        let c0 = vec3f(0.160, 0.022, 0.008);
        let c1 = vec3f(0.680, 0.095, 0.014);
        let c2 = vec3f(1.420, 0.310, 0.028);
        let c3 = vec3f(2.280, 0.960, 0.140);
        let c4 = vec3f(3.050, 2.250, 0.920);
        var col = mix(c0, c1, smoothstep(0.04, 0.30, t));
        col = mix(col, c2, smoothstep(0.28, 0.60, t));
        col = mix(col, c3, smoothstep(0.58, 0.84, t));
        col = mix(col, c4, smoothstep(0.84, 1.00, t));
        return col;
    }

    // Graphite classic warm ember hearth
    let c0 = vec3f(0.050, 0.003, 0.001);
    let c1 = vec3f(0.560, 0.032, 0.003);
    let c2 = vec3f(1.520, 0.270, 0.014);
    let c3 = vec3f(2.550, 1.060, 0.130);
    let c4 = vec3f(3.380, 2.620, 1.420);
    var col = mix(c0, c1, smoothstep(0.04, 0.30, t));
    col = mix(col, c2, smoothstep(0.28, 0.60, t));
    col = mix(col, c3, smoothstep(0.58, 0.84, t));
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
    return pow(c, vec3f(1.0 / 2.2));
}

// Evaluates a single silky, band-limited volumetric flame tongue:
// returns vec3f(body_density, core_temperature, outer_veil).
fn fluid_tongue(
    x: f32,
    h: f32,
    t: f32,
    width_scale: f32,
    height_scale: f32,
    seed: f32,
    detail_damp: f32,
) -> vec3f {
    let nh = clamp(h / max(height_scale, 0.18), 0.0, 1.45);
    let rise = mix(1.45, 2.55, clamp(nh, 0.0, 1.0));

    // Gentle low-frequency fluid coordinates (strictly Nyquist-safe).
    let base_p = vec2f(x * 1.28 / max(width_scale, 0.20) + seed, nh * 1.65 - t * rise);

    // Smooth curl advection creates authentic sinuous Kelvin-Helmholtz flame ribbons.
    let c1 = curl_vel(base_p * 0.62 + vec2f(seed * 0.6, -t * 0.42));
    let adv = base_p + c1 * (0.34 + 0.68 * smoothstep(0.04, 0.88, nh));

    let ribbon = soft_ribbons(adv * 0.96, detail_damp);
    let billow = smooth_fbm3(adv * 1.08 + vec2f(2.3, -t * 0.62), detail_damp);

    // Fluid sinusoidal + buoyancy sway bends upper tongues gracefully like real moving fire.
    let sway = (c1.x * 0.32 + sin(nh * 4.8 - t * 2.6 + seed) * 0.11) * smoothstep(0.03, 0.86, nh);
    let taper = mix(0.96, 0.12, pow(clamp(nh, 0.0, 1.0), 0.78));
    let dx = (x + sway * width_scale) / max(width_scale * taper, 0.055);

    // Smooth teardrop optical depth profile with organic internal ribbon folds.
    let radial = exp(-(dx * dx) * 1.55);
    let vertical = pow(clamp(1.0 - nh * 0.92, 0.0, 1.0), 0.86);
    let root_lift = smoothstep(0.0, 0.10, nh);

    // Sculpted translucent luminous sheets & smooth dark entrained buoyancy curls (zero pixelation).
    let fold = smoothstep(0.22, 0.80, billow);
    let shape = radial * vertical * (0.64 + 0.72 * ribbon)
        + (ribbon - 0.44) * radial * vertical * 0.52
        - (1.0 - fold) * 0.38 * (0.35 + 0.65 * nh) * radial;

    // Wide smoothstep transitions preserve silky photographic edges while revealing dark fold depth.
    let density = smoothstep(0.12, 0.58, shape) * root_lift;
    let veil = smoothstep(0.02, 0.40, shape) * root_lift * 0.44;

    // Sculpted incandescent core strictly along inner combustion ribbons so rich fiery midtones
    // dominate rather than blowing out into a flat white triangle.
    let core_radial = exp(-(dx * dx) * 4.40);
    let core_height = smoothstep(0.03, 0.18, nh) * (1.0 - smoothstep(0.20, 0.70, nh));
    let ribbon_peak = ribbon * ribbon;
    let inner_heat = core_radial * core_height * (0.35 + 0.65 * ribbon_peak);
    let temp = clamp(
        density * (0.20 + 0.50 * ribbon_peak) + inner_heat * 0.48 - (1.0 - fold) * 0.22,
        0.0,
        1.0,
    );
    return vec3f(density, temp, veil);
}

// Soft bokeh ember motes rising gracefully with resolution-adaptive anti-aliasing.
fn ember_motes(uv: vec2f, t: f32, intensity: f32, center_x: f32, span_x: f32, aspect: f32) -> vec2f {
    if (!(intensity > 0.20)) {
        return vec2f(0.0);
    }
    let h = 1.0 - uv.y;
    let aa_radius = max(2.2 / max(burn.height, 1.0), 0.014);
    var bright = 0.0;
    var heat = 0.0;
    for (var i = 0; i < 7; i = i + 1) {
        let fi = f32(i);
        let speed = 0.34 + 0.18 * fract(sin(fi * 41.7 + 2.3) * 437.5);
        let cycle = t * speed + fi * 0.217;
        let phase = fract(cycle);
        let id = floor(cycle);
        let rnd_x = fract(sin(fi * 91.7 + id * 23.1) * 913.1) - 0.5;
        let drift_dir = (fract(sin(fi * 57.3 + id * 13.7) * 521.7) - 0.5) * 0.18;
        let sx = center_x + rnd_x * span_x + drift_dir * phase + sin(phase * 8.5 + fi * 2.3 + t * 1.3) * 0.028 * phase;
        let sy = 0.10 + phase * 0.84;

        let delta = vec2f((uv.x - sx) * aspect, h - sy);
        let tangent = normalize(vec2f(drift_dir * aspect * 0.35, 1.0));
        let normal = vec2f(-tangent.y, tangent.x);
        let along = dot(delta, tangent) * 0.52;
        let across = dot(delta, normal) * 1.35;
        let d = length(vec2f(across, along));

        let life = smoothstep(0.04, 0.18, phase) * (1.0 - smoothstep(0.50, 0.96, phase));
        // Soft Gaussian bokeh disc (never a hard 1px dot).
        let glow = exp(-(d * d) / max(aa_radius * aa_radius, 1e-4)) * life * 0.85;
        bright = bright + glow;
        heat = max(heat, glow * (1.0 - 0.35 * phase));
    }
    let scale = smoothstep(0.20, 0.85, intensity);
    return vec2f(clamp(bright, 0.0, 1.3) * scale, clamp(heat, 0.0, 1.0));
}

@fragment fn fragment(in: Vertex) -> @location(0) vec4f {
    let intensity = clamp(burn.intensity, 0.0, 1.0);
    if (!(intensity > 0.001)) {
        return vec4f(0.0);
    }

    let uv = in.uv;
    let h = clamp(1.0 - uv.y, 0.0, 1.0);
    let t = burn.time;
    let min_dim = max(min(burn.width, burn.height), 1.0);
    let aspect = clamp(max(burn.width, 1.0) / max(burn.height, 1.0), 0.1, 16.0);
    // Smoothly attenuate finest octave on compact viewports so zero pixelation ever appears.
    let detail_damp = smoothstep(48.0, 160.0, min_dim);

    // Wide card hearth backdrop anchors the silky fire in the right 44%, keeping left text razor-sharp.
    let wide_stage = smoothstep(2.0, 2.6, aspect);
    if (uv.x < mix(0.0, 0.38, wide_stage)) {
        return vec4f(0.0);
    }
    let center_x = mix(0.50, 0.79, wide_stage);
    let half_span = mix(0.50, 0.22, wide_stage);
    let x = (uv.x - center_x) / max(half_span, 0.12);

    let reach = mix(0.42, 0.95, pow(intensity, 0.68));

    // Three smoothly fused fluid curtains (primary roaring plume + flanking wisps + luminous inner tongue).
    let main_p = fluid_tongue(x, h, t, mix(0.50, 0.72, intensity), reach, 1.4, detail_damp);
    let left_p = fluid_tongue(x + 0.36, h, t * 1.07, mix(0.32, 0.48, intensity), reach * 0.78, 8.2, detail_damp);
    let right_p = fluid_tongue(x - 0.34, h, t * 0.94, mix(0.32, 0.48, intensity), reach * 0.76, 15.7, detail_damp);
    let heart_p = fluid_tongue(x - 0.05, h, t * 1.18, mix(0.28, 0.42, intensity), reach * 0.88, 22.9, detail_damp);

    let flanks = smax(left_p.x * 0.90, right_p.x * 0.90, 0.18);
    let body_d = smax(main_p.x, flanks, 0.22);
    let density = clamp(smax(body_d, heart_p.x * 0.96, 0.16), 0.0, 1.0);
    let veil = clamp(max(max(main_p.z, heart_p.z), max(left_p.z, right_p.z) * 0.85), 0.0, 1.0);

    let back_temp = smax(main_p.y, smax(left_p.y * 0.86, right_p.y * 0.86, 0.14), 0.16);
    let raw_temp = smax(back_temp * 0.90, heart_p.y * 1.02, 0.14);
    let temp = clamp(raw_temp * mix(0.48, 0.98, intensity), 0.0, 1.0);

    // Silky feathered stage boundaries (zero hard clips).
    let edge_right = smoothstep(0.0, 0.07, 1.0 - uv.x);
    let edge_left = smoothstep(mix(0.0, 0.46, wide_stage), mix(0.14, 0.62, wide_stage), uv.x);
    let edge_top = smoothstep(0.0, 0.14, uv.y);
    let base_curve = smoothstep(0.0, 0.13, h - 0.03 * min(x * x, 1.8));
    let mask = edge_left * edge_right * edge_top * base_curve;

    let is_paper = burn.theme_mode >= 1.5;
    let is_midnight = burn.theme_mode > 0.5 && !is_paper;

    var hdr = theme_fire_hdr(temp, burn.theme_mode);

    // Authentic cobalt hydrocarbon combustion root on Graphite intense burns;
    // deep violet-indigo plasma root on Midnight intense burns.
    let root_zone = smoothstep(0.52, 1.0, intensity)
        * smoothstep(0.02, 0.11, h)
        * (1.0 - smoothstep(0.11, 0.26, h))
        * exp(-(x * x) * 2.4)
        * density;
    let root_tint = select(
        vec3f(0.16, 0.48, 1.85),
        vec3f(0.42, 0.20, 1.95),
        is_midnight,
    );
    if (!is_paper) {
        hdr = mix(hdr, root_tint, root_zone * 0.36);
    }

    // Soft rising bokeh ember motes tinted to the active theme's fire palette.
    let sp = ember_motes(uv, t, intensity, center_x, half_span * 1.50, aspect);
    let spark_mask = smoothstep(mix(0.0, 0.42, wide_stage), mix(0.10, 0.58, wide_stage), uv.x)
        * edge_right
        * edge_top;
    let spark_energy = sp.x * spark_mask;
    let spark_col = theme_fire_hdr(clamp(0.68 + 0.32 * sp.y, 0.0, 1.0), burn.theme_mode) * 1.15;
    hdr = hdr + spark_col * spark_energy;

    let linear_fire = aces_filmic(hdr);
    let visible = clamp(max(density, veil * 0.65), 0.0, 1.0);
    let body_alpha = clamp(
        (pow(visible, 0.88) * 0.96 + spark_energy * 0.85) * mask * smoothstep(0.0, 0.10, intensity),
        0.0,
        1.0,
    );

    if (is_paper) {
        // High-contrast studio copper-vermilion flame sculpted smoothly on light Paper (#E3E9F0).
        let rim = smoothstep(0.06, 0.34, visible) * (1.0 - smoothstep(0.32, 0.68, visible));
        let deep_rim = vec3f(0.18, 0.024, 0.008);
        let rich_copper = vec3f(0.76, 0.14, 0.016);
        let sculpted = mix(
            deep_rim,
            linear_fire * vec3f(1.0, 0.86, 0.62),
            smoothstep(0.10, 0.58, density),
        );
        let final_linear = mix(sculpted, rich_copper, rim * 0.46);
        let alpha = clamp(
            max(smoothstep(0.04, 0.40, visible) * 0.96 * mask, spark_energy * 0.88),
            0.0,
            1.0,
        );
        let col = encode_output(final_linear);
        return vec4f(col * alpha, alpha);
    }

    // Dark themes (Graphite / Midnight): smooth optical hearth radiance matching the theme fire color.
    let hearth_dist = length(vec2f(x * 0.82, (h - 0.26) * 1.30));
    let bloom = exp(-(hearth_dist * hearth_dist) * 3.8)
        * 0.24
        * intensity
        * edge_right
        * edge_top
        * smoothstep(mix(0.0, 0.40, wide_stage), mix(0.12, 0.62, wide_stage), uv.x);
    let bloom_tint = select(vec3f(0.95, 0.24, 0.03), vec3f(0.16, 0.48, 1.10), is_midnight);
    let bloom_linear = bloom_tint * bloom;
    let col = encode_output(linear_fire);
    let bloom_col = encode_output(bloom_linear);
    let out_rgb = clamp(col * body_alpha + bloom_col, vec3f(0.0), vec3f(1.0));
    return vec4f(out_rgb, clamp(max(body_alpha, bloom * 0.72), 0.0, 1.0));
}
