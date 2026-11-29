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

// 5-octave rotated FBM eliminates vertical/horizontal banding.
fn fbm5(p_in: vec2f) -> f32 {
    let rot = mat2x2<f32>(0.80, -0.60, 0.60, 0.80);
    var p = p_in;
    var val = 0.0;
    var amp = 0.52;
    for (var i = 0; i < 5; i = i + 1) {
        val = val + amp * grad_noise(p);
        p = rot * (p * 2.07) + vec2f(11.3, 7.1);
        amp = amp * 0.50;
    }
    return val;
}

// 3-octave FBM for large-scale buoyancy domain warping.
fn fbm3(p_in: vec2f) -> f32 {
    let rot = mat2x2<f32>(0.80, -0.60, 0.60, 0.80);
    var p = p_in;
    var val = 0.0;
    var amp = 0.56;
    for (var i = 0; i < 3; i = i + 1) {
        val = val + amp * grad_noise(p);
        p = rot * (p * 2.03) + vec2f(5.7, 9.2);
        amp = amp * 0.48;
    }
    return val;
}

// Physical linear-HDR blackbody radiation curve.
fn blackbody_hdr(temp: f32) -> vec3f {
    let t = clamp(temp, 0.0, 1.0);
    let c0 = vec3f(0.14, 0.008, 0.001);
    let c1 = vec3f(0.92, 0.095, 0.004);
    let c2 = vec3f(2.05, 0.480, 0.028);
    let c3 = vec3f(2.90, 1.480, 0.240);
    let c4 = vec3f(3.60, 3.100, 2.250);

    var col = mix(c0, c1, smoothstep(0.02, 0.30, t));
    col = mix(col, c2, smoothstep(0.26, 0.58, t));
    col = mix(col, c3, smoothstep(0.54, 0.82, t));
    col = mix(col, c4, smoothstep(0.78, 0.99, t));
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

// Evaluates a single buoyant turbulent flame tongue at local (x, h).
fn flame_tongue(x: f32, h: f32, t: f32, scale_w: f32, scale_h: f32, seed: f32) -> f32 {
    let nh = h / max(scale_h, 0.15);
    let speed = mix(1.85, 3.35, clamp(nh, 0.0, 1.0));
    let p = vec2f(x * 2.4 / max(scale_w, 0.15) + seed, nh * 2.6 - t * speed);

    // Two-stage upward domain warp creates curling, licking flame tips.
    let wx = fbm3(p * 0.95 + vec2f(seed * 1.7, -t * 0.9)) - 0.5;
    let wy = fbm3(p * 1.15 + vec2f(4.2 - seed, -t * 1.35)) - 0.5;
    let warp = vec2f(wx * (0.48 + 0.85 * nh), wy * 0.45);

    let detail = fbm5(p * 1.55 + warp * 1.65);
    let fine = grad_noise(p * 4.4 + warp * 2.8 - vec2f(0.0, t * 2.4));

    // Taper width smoothly as hot gas rises and pinches into wisps.
    let sway = (wx * 0.34 + sin(nh * 5.2 - t * 3.1 + seed) * 0.08) * smoothstep(0.02, 0.85, nh);
    let taper = mix(1.0, 0.24, pow(clamp(nh, 0.0, 1.0), 0.72));
    let dx = (x + sway * scale_w) / max(scale_w * taper, 0.06);

    let base_round = smoothstep(0.0, 0.22, nh);
    let radial = max(0.0, 1.0 - dx * dx);
    let height_falloff = pow(clamp(1.0 - nh * 0.96, 0.0, 1.0), 1.15);

    let turb = (detail - 0.46) * (0.68 + 0.45 * nh) + (fine - 0.5) * 0.18 * nh;
    return radial * height_falloff * base_round + turb * radial * 0.88;
}

// Drifting incandescent micro-embers rising in the updraft.
fn sparks(uv: vec2f, t: f32, intensity: f32) -> f32 {
    if (intensity <= 0.25) {
        return 0.0;
    }
    let h = 1.0 - uv.y;
    var glow = 0.0;
    for (var i = 0; i < 6; i = i + 1) {
        let fi = f32(i);
        let speed = 0.42 + 0.13 * fract(sin(fi * 37.3 + 1.1) * 437.5);
        let phase = fract(t * speed + fi * 0.193);
        let base_x = 0.24 + 0.52 * fract(sin(fi * 91.7 + floor(t * speed + fi * 0.193) * 17.3) * 913.1);
        let drift = sin(phase * 9.0 + fi * 2.3 + t * 1.4) * 0.065 * phase;
        let pos = vec2f(base_x + drift, phase * 0.86 + 0.10);
        let d = length((vec2f(uv.x, h) - pos) * vec2f(burn.width / max(burn.height, 1.0), 1.0));
        let life = smoothstep(0.04, 0.22, phase) * (1.0 - smoothstep(0.42, 0.96, phase));
        glow = glow + (1.0 - smoothstep(0.004, 0.042, d)) * life;
    }
    return clamp(glow, 0.0, 1.4) * smoothstep(0.25, 0.85, intensity);
}

@fragment fn fragment(in: Vertex) -> @location(0) vec4f {
    let intensity = clamp(burn.intensity, 0.0, 1.0);
    if (intensity <= 0.001) {
        return vec4f(0.0);
    }

    let uv = in.uv;
    let h = clamp(1.0 - uv.y, 0.0, 1.0);
    let x = (uv.x - 0.5) * 2.0;
    let t = burn.time;

    // Height & energy scale smoothly across Embers -> Flames -> Blaze -> Full fire.
    let reach = mix(0.46, 0.96, pow(intensity, 0.72));

    // Multi-plume hearth with sculpted negative space between licking flame tongues.
    let p_main = flame_tongue(x, h, t, mix(0.38, 0.56, intensity), reach, 1.3);
    let p_left = flame_tongue(x + 0.40, h, t * 1.11, mix(0.24, 0.36, intensity), reach * 0.76, 7.9);
    let p_right = flame_tongue(x - 0.42, h, t * 0.91, mix(0.22, 0.34, intensity), reach * 0.72, 14.2);

    let field = max(p_main, max(p_left * 0.90, p_right * 0.88));
    let density = smoothstep(0.08, 0.64, field);

    // Tight incandescent heart tapered softly near the base so it never clips flat.
    let core_field = max(p_main - 0.30, max(p_left, p_right) - 0.34);
    let core = smoothstep(0.06, 0.58, core_field)
        * smoothstep(0.04, 0.22, h)
        * (1.0 - smoothstep(0.20, 0.72, h));

    // Gently arched elliptical bottom fade + wide side/top feathering (zero flat line).
    let edge_x = smoothstep(0.0, 0.22, uv.x) * smoothstep(0.0, 0.22, 1.0 - uv.x);
    let edge_top = smoothstep(0.0, 0.14, uv.y);
    let arch_bottom = smoothstep(0.0, 0.26, h - 0.11 * x * x);
    let mask = edge_x * edge_top * arch_bottom;

    let temp = clamp(
        (density * 0.48 + core * 0.60) * mix(0.48, 0.98, intensity),
        0.0,
        1.0,
    );

    let is_paper = burn.theme_mode > 1.5;
    let is_midnight = burn.theme_mode > 0.5 && !is_paper;

    var hdr = blackbody_hdr(temp);

    // Subtle authentic blue hydrocarbon combustion root on high-intensity burns.
    let blue_root = smoothstep(0.65, 1.0, intensity)
        * smoothstep(0.04, 0.14, h)
        * (1.0 - smoothstep(0.14, 0.26, h))
        * (1.0 - smoothstep(0.0, 0.42, abs(x)))
        * density;
    hdr = mix(hdr, vec3f(0.16, 0.48, 1.55), blue_root * 0.34);

    // Add drifting micro-embers.
    let ember = sparks(uv, t, intensity) * edge_x * edge_top;
    hdr = hdr + vec3f(2.8, 1.35, 0.24) * ember;

    if (is_midnight) {
        hdr = hdr * 1.08;
    }

    let linear_fire = aces_filmic(hdr);
    let body_alpha = clamp((density * 0.96 + ember * 0.85) * mask * smoothstep(0.0, 0.12, intensity), 0.0, 1.0);

    if (is_paper) {
        // Sculptural high-contrast linear-light palette on Paper (#E3E9F0):
        // deep crimson-umber silhouette framing rich vermilion-orange and warm gold core.
        let rim = smoothstep(0.06, 0.28, field) * (1.0 - smoothstep(0.24, 0.54, field));
        let deep_rim = vec3f(0.20, 0.015, 0.004);
        let vivid_mid = vec3f(0.68, 0.11, 0.008);
        let warm_fire = mix(deep_rim, linear_fire * vec3f(1.0, 0.84, 0.62), smoothstep(0.08, 0.52, density));
        let final_linear = mix(warm_fire, vivid_mid, rim * 0.42);
        let alpha = clamp(
            max(smoothstep(0.06, 0.34, field) * 0.97 * mask, ember * 0.90),
            0.0,
            1.0,
        );
        let col = encode_output(final_linear);
        return vec4f(col * alpha, alpha);
    }

    // Dark themes (Graphite / Midnight): premultiplied flame body + seamlessly feathered hearth glow.
    let hearth_dist = length(vec2f(x * 1.05, (h - 0.28) * 1.55));
    let bloom = exp(-(hearth_dist * hearth_dist) * 5.2) * 0.20 * intensity * mask * mask;
    let bloom_linear = vec3f(0.95, 0.22, 0.02) * bloom;
    let col = encode_output(linear_fire);
    let bloom_col = encode_output(bloom_linear);
    let out_rgb = clamp(col * body_alpha + bloom_col, vec3f(0.0), vec3f(1.0));
    return vec4f(out_rgb, body_alpha);
}
