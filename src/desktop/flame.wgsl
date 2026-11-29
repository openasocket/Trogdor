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

// Smooth C2 quintic 2D gradient noise (zero grid artifacts).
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

// Fast 2-octave FBM for divergence-free curl potential (cuts fragment ALU ~3-4x with full curl roll-up).
fn fbm2(p_in: vec2f) -> f32 {
    let rot = mat2x2<f32>(0.80, -0.60, 0.60, 0.80);
    let n0 = grad_noise(p_in);
    let n1 = grad_noise(rot * (p_in * 2.04) + vec2f(11.3, 7.1));
    return n0 * 0.66 + n1 * 0.34;
}

// 4-octave rotated FBM for smooth turbulent buoyancy fields.
fn fbm4(p_in: vec2f) -> f32 {
    let rot = mat2x2<f32>(0.80, -0.60, 0.60, 0.80);
    var p = p_in;
    var val = 0.0;
    var amp = 0.54;
    for (var i = 0; i < 4; i = i + 1) {
        val = val + amp * grad_noise(p);
        p = rot * (p * 2.06) + vec2f(11.3, 7.1);
        amp = amp * 0.49;
    }
    return val;
}

// 5-octave sharpened ridged turbulence produces crisp folded luminous flame ribbons
// and dark entrained air pockets like real high-speed fire photography.
fn ridged5(p_in: vec2f) -> f32 {
    let rot = mat2x2<f32>(0.80, -0.60, 0.60, 0.80);
    var p = p_in;
    var val = 0.0;
    var amp = 0.52;
    var weight = 1.0;
    for (var i = 0; i < 5; i = i + 1) {
        let n = 1.0 - abs(grad_noise(p) * 2.0 - 1.0);
        let r = n * n * weight;
        weight = clamp(r * 1.45, 0.15, 1.0);
        val = val + amp * r;
        p = rot * (p * 2.12) + vec2f(9.7, 13.4);
        amp = amp * 0.50;
    }
    return val;
}

// Divergence-free 2D curl velocity from a rising potential field creates authentic
// Kelvin-Helmholtz vortex roll-up at flame edges.
fn curl_vel(p: vec2f) -> vec2f {
    let eps = 0.08;
    let n_x1 = fbm2(p + vec2f(eps, 0.0));
    let n_x0 = fbm2(p - vec2f(eps, 0.0));
    let n_y1 = fbm2(p + vec2f(0.0, eps));
    let n_y0 = fbm2(p - vec2f(0.0, eps));
    let dndy = (n_y1 - n_y0) / (2.0 * eps);
    let dndx = (n_x1 - n_x0) / (2.0 * eps);
    return vec2f(dndy, -dndx);
}

// Physical linear-HDR blackbody curve calibrated for photographic fire contrast:
// deep crimson outer wisps -> blazing vermilion -> rich flame orange -> gold -> thin white-hot ridges.
fn blackbody_hdr(temp: f32) -> vec3f {
    let t = clamp(temp, 0.0, 1.0);
    let c0 = vec3f(0.03, 0.001, 0.0002); // dark charred crimson edge
    let c1 = vec3f(0.48, 0.018, 0.001);  // deep photographic fire red
    let c2 = vec3f(1.45, 0.190, 0.006);  // vivid turbulent flame orange
    let c3 = vec3f(2.45, 0.880, 0.065);  // luminous amber-gold ribbons
    let c4 = vec3f(3.30, 2.350, 0.950);  // selective incandescent cream-gold filaments

    var col = mix(c0, c1, smoothstep(0.04, 0.30, t));
    col = mix(col, c2, smoothstep(0.28, 0.62, t));
    col = mix(col, c3, smoothstep(0.60, 0.86, t));
    col = mix(col, c4, smoothstep(0.86, 1.00, t));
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

// Evaluates a single photographic turbulent flame plume:
// returns vec2f(flame_density, hot_filament_temperature).
fn fire_plume(x: f32, h: f32, t: f32, width_scale: f32, height_scale: f32, seed: f32) -> vec2f {
    let nh = h / max(height_scale, 0.18);
    let rise_speed = mix(2.1, 3.8, clamp(nh, 0.0, 1.0));

    // Aspect-balanced coordinates for crisp curling eddies.
    let base_p = vec2f(x * 1.9 / max(width_scale, 0.18) + seed, nh * 2.15 - t * rise_speed);

    // Two-pass curl advection folds ambient air pockets into curling flame curtains.
    let c1 = curl_vel(base_p * 0.72 + vec2f(seed * 0.8, -t * 0.55));
    let curl_strength = (0.28 + 0.72 * smoothstep(0.05, 0.92, nh));
    let adv1 = base_p + c1 * curl_strength * 0.75;

    let c2 = curl_vel(adv1 * 1.45 + vec2f(3.7 - seed, -t * 1.15));
    let adv2 = adv1 + c2 * (0.18 + 0.34 * nh);

    // Ridged filaments create bright luminous sheets; billowy FBM carves dark air cutouts.
    let ribbons = ridged5(adv2 * 1.15);
    let billows = fbm4(adv1 * 1.35 + vec2f(0.0, -t * 0.85));
    let fine_licks = ridged5(adv2 * 2.85 - vec2f(0.0, t * 2.6));

    // Dynamic sideways whip increases gracefully toward detached licking tips.
    let whip = (c1.x * 0.24 + sin(nh * 5.8 - t * 3.4 + seed) * 0.05) * smoothstep(0.04, 0.90, nh);
    let taper = mix(1.0, 0.16, pow(clamp(nh, 0.0, 1.0), 0.78));
    let dx = (x + whip * width_scale) / max(width_scale * taper, 0.045);

    // Radial body envelope with natural turbulent edge breakup.
    let radial = max(0.0, 1.0 - dx * dx);
    let vertical = pow(clamp(1.0 - nh * 0.98, 0.0, 1.0), 0.92);
    let root_lift = smoothstep(0.0, 0.10, nh);

    // Carve dark entrained air pockets into upper & mid plume for unmistakable photographic realism.
    let pocket_cut = smoothstep(0.28, 0.78, billows) * (0.45 + 0.55 * nh);
    let turbulent_shape = radial * vertical * (0.68 + 0.92 * ribbons)
        + (ribbons - 0.36) * radial * (0.62 + 0.50 * nh)
        + (fine_licks - 0.42) * radial * 0.36 * nh
        - (1.0 - pocket_cut) * 0.46 * nh;

    let density = smoothstep(0.10, 0.56, turbulent_shape) * root_lift;

    // Hot filament temperature concentrates strictly along sharp inner combustion ridges,
    // leaving rich crimson & orange turbulent folds visible instead of clipping to flat white.
    let ridge_heat = pow(clamp(ribbons * 1.15, 0.0, 1.0), 1.85);
    let pocket_cool = (1.0 - smoothstep(0.32, 0.76, billows)) * 0.28;
    let core_focus = max(0.0, 1.0 - (dx * 1.55) * (dx * 1.55))
        * smoothstep(0.03, 0.18, nh)
        * (1.0 - smoothstep(0.18, 0.72, nh));
    let temp = clamp(
        density * (0.24 + 0.52 * ridge_heat) + core_focus * (0.18 + 0.34 * ridge_heat) - pocket_cool,
        0.0,
        1.0,
    );
    return vec2f(density, temp);
}

// Motion-streaked incandescent sparks rising in the hot updraft.
fn sparks(uv: vec2f, t: f32, intensity: f32, center_x: f32, span_x: f32, aspect: f32) -> vec2f {
    if (!(intensity > 0.18)) {
        return vec2f(0.0);
    }
    let h = 1.0 - uv.y;
    var bright = 0.0;
    var heat = 0.0;
    for (var i = 0; i < 10; i = i + 1) {
        let fi = f32(i);
        let speed = 0.46 + 0.24 * fract(sin(fi * 41.7 + 2.3) * 437.5);
        let cycle = t * speed + fi * 0.173;
        let phase = fract(cycle);
        let id = floor(cycle);
        let rnd_x = fract(sin(fi * 91.7 + id * 23.1) * 913.1) - 0.5;
        let drift_dir = (fract(sin(fi * 57.3 + id * 13.7) * 521.7) - 0.5) * 0.22;
        let sx = center_x + rnd_x * span_x + drift_dir * phase + sin(phase * 11.0 + fi * 2.7 + t * 1.6) * 0.035 * phase;
        let sy = 0.08 + phase * 0.88;

        // Elongate each spark slightly along its upward motion vector for real exposure blur.
        let delta = vec2f((uv.x - sx) * aspect, h - sy);
        let tangent = normalize(vec2f(drift_dir * aspect * 0.45, 1.0));
        let normal = vec2f(-tangent.y, tangent.x);
        let along = dot(delta, tangent) * 0.42;
        let across = dot(delta, normal) * 1.65;
        let d = length(vec2f(across, along));

        let life = smoothstep(0.02, 0.14, phase) * (1.0 - smoothstep(0.45, 0.96, phase));
        let streak = (1.0 - smoothstep(0.002, 0.024, d)) * life;
        bright = bright + streak;
        heat = max(heat, streak * (1.0 - 0.45 * phase));
    }
    let scale = smoothstep(0.18, 0.85, intensity);
    return vec2f(clamp(bright, 0.0, 1.6) * scale, clamp(heat, 0.0, 1.0));
}

@fragment fn fragment(in: Vertex) -> @location(0) vec4f {
    let intensity = clamp(burn.intensity, 0.0, 1.0);
    if (!(intensity > 0.001)) {
        return vec4f(0.0);
    }

    let uv = in.uv;
    let h = clamp(1.0 - uv.y, 0.0, 1.0);
    let t = burn.time;
    let aspect = clamp(max(burn.width, 1.0) / max(burn.height, 1.0), 0.1, 16.0);

    // When rendered as a wide card hearth backdrop (aspect > 2.2), anchor the roaring fire
    // cleanly in the right 44% and skip the left ~40% entirely so typography stays crisp & GPU work stays light.
    let wide_stage = smoothstep(2.0, 2.6, aspect);
    if (uv.x < mix(0.0, 0.39, wide_stage)) {
        return vec4f(0.0);
    }
    let center_x = mix(0.50, 0.79, wide_stage);
    let half_span = mix(0.50, 0.22, wide_stage);
    let x = (uv.x - center_x) / max(half_span, 0.12);

    // Plume reach scales dynamically from glowing embers (0.25) to roaring full fire (1.0).
    let reach = mix(0.38, 0.92, pow(intensity, 0.68));

    // Layered multi-curtain fire: deep roaring center + flanking curling tongues + foreground bright licks.
    let main_p = fire_plume(x, h, t, mix(0.46, 0.68, intensity), reach, 1.3);
    let left_p = fire_plume(x + 0.42, h, t * 1.09, mix(0.28, 0.44, intensity), reach * 0.76, 8.7);
    let right_p = fire_plume(x - 0.38, h, t * 0.93, mix(0.28, 0.44, intensity), reach * 0.74, 15.1);
    let lick_p = fire_plume(x - 0.08, h, t * 1.24, mix(0.24, 0.38, intensity), reach * 0.90, 23.4);

    let back_density = max(main_p.x, max(left_p.x * 0.92, right_p.x * 0.90));
    let front_density = lick_p.x;
    let density = clamp(max(back_density, front_density * 0.96), 0.0, 1.0);

    // Combine temperature preserving crisp dark fold contrast between curtains.
    let back_temp = max(main_p.y, max(left_p.y * 0.88, right_p.y * 0.88));
    let raw_temp = max(back_temp * 0.90, lick_p.y * 1.00);
    let temp = clamp(raw_temp * mix(0.46, 0.96, intensity), 0.0, 1.0);

    // Cleanly feathered stage boundaries (zero hard clip lines, zero text overlap on left, clean top taper).
    let edge_right = smoothstep(0.0, 0.06, 1.0 - uv.x);
    let edge_left = smoothstep(mix(0.0, 0.48, wide_stage), mix(0.14, 0.62, wide_stage), uv.x);
    let edge_top = smoothstep(0.0, 0.12, uv.y);
    let base_curve = smoothstep(0.0, 0.14, h - 0.04 * min(x * x, 1.8));
    let mask = edge_left * edge_right * edge_top * base_curve;

    let is_paper = burn.theme_mode > 1.5;
    let is_midnight = burn.theme_mode > 0.5 && !is_paper;

    var hdr = blackbody_hdr(temp);

    // Authentic cobalt-blue hydrocarbon combustion root on intense burns.
    let blue_root = smoothstep(0.55, 1.0, intensity)
        * smoothstep(0.02, 0.10, h)
        * (1.0 - smoothstep(0.10, 0.24, h))
        * (1.0 - smoothstep(0.0, 0.58, abs(x)))
        * density;
    hdr = mix(hdr, vec3f(0.14, 0.46, 1.85), blue_root * 0.42);

    // Add rising motion-streaked incandescent sparks.
    let sp = sparks(uv, t, intensity, center_x, half_span * 1.55, aspect);
    let spark_mask = smoothstep(mix(0.0, 0.42, wide_stage), mix(0.10, 0.58, wide_stage), uv.x)
        * edge_right
        * edge_top;
    let spark_energy = sp.x * spark_mask;
    let spark_col = mix(vec3f(2.4, 0.62, 0.06), vec3f(3.6, 2.4, 1.1), sp.y);
    hdr = hdr + spark_col * spark_energy;

    if (is_midnight) {
        hdr = hdr * 1.06;
    }

    let linear_fire = aces_filmic(hdr);
    let body_alpha = clamp(
        (pow(density, 0.85) * 0.98 + spark_energy * 0.92) * mask * smoothstep(0.0, 0.10, intensity),
        0.0,
        1.0,
    );

    if (is_paper) {
        // High-contrast studio-photographic flame palette on Paper (#E3E9F0):
        // dark smoky crimson-umber edge framing vivid vermilion ribbons and luminous amber core.
        let rim = smoothstep(0.06, 0.30, density) * (1.0 - smoothstep(0.28, 0.62, density));
        let deep_smoke_rim = vec3f(0.14, 0.012, 0.004);
        let rich_vermilion = vec3f(0.74, 0.10, 0.008);
        let sculpted = mix(
            deep_smoke_rim,
            linear_fire * vec3f(1.0, 0.82, 0.56),
            smoothstep(0.08, 0.55, density),
        );
        let final_linear = mix(sculpted, rich_vermilion, rim * 0.48);
        let alpha = clamp(
            max(smoothstep(0.05, 0.34, density) * 0.98 * mask, spark_energy * 0.94),
            0.0,
            1.0,
        );
        let col = encode_output(final_linear);
        return vec4f(col * alpha, alpha);
    }

    // Dark themes (Graphite / Midnight): premultiplied photographic flames + warm ambient hearth radiance
    // kept cleanly on the right hearth so left-side typography stays razor-sharp.
    let hearth_dist = length(vec2f(x * 0.85, (h - 0.24) * 1.35));
    let bloom = exp(-(hearth_dist * hearth_dist) * 4.2)
        * 0.22
        * intensity
        * edge_right
        * edge_top
        * smoothstep(mix(0.0, 0.40, wide_stage), mix(0.12, 0.62, wide_stage), uv.x);
    let bloom_linear = vec3f(0.92, 0.18, 0.015) * bloom;
    let col = encode_output(linear_fire);
    let bloom_col = encode_output(bloom_linear);
    let out_rgb = clamp(col * body_alpha + bloom_col, vec3f(0.0), vec3f(1.0));
    return vec4f(out_rgb, clamp(max(body_alpha, bloom * 0.75), 0.0, 1.0));
}
