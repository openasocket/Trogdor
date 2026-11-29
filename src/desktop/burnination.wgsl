struct SplashUniform {
    time: f32,
    width: f32,
    height: f32,
    theme_mode: f32,
    snout_x: f32,
    snout_y: f32,
    aim_rad: f32,
    jet_reach: f32,
    jet_power: f32,
    shockwave: f32,
    ember_alpha: f32,
    is_srgb: f32,
    hero_cx: f32,
    hero_cy: f32,
    hero_w: f32,
    hero_h: f32,
    hero_rot: f32,
    hero_sx: f32,
    hero_sy: f32,
    hero_alpha: f32,
    flex_accent: f32,
    _pad1: f32,
    _pad2: f32,
    _pad3: f32,
}

@group(0) @binding(0) var<uniform> u: SplashUniform;
@group(0) @binding(1) var hero_tex: texture_2d<f32>;
@group(0) @binding(2) var hero_sampler: sampler;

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

fn grad3_dot(i: vec3<i32>, f: vec3f) -> f32 {
    var h = bitcast<u32>(i.x) * 374761393u
        + bitcast<u32>(i.y) * 668265263u
        + bitcast<u32>(i.z) * 2147483647u;
    h = (h ^ (h >> 13u)) * 1274126177u;
    h = h ^ (h >> 16u);
    let g = h & 15u;
    let uu = select(f.y, f.x, g < 8u);
    let vv = select(select(f.z, f.x, g == 12u || g == 14u), f.y, g < 4u);
    let s0 = select(uu, -uu, (g & 1u) != 0u);
    let s1 = select(vv, -vv, (g & 2u) != 0u);
    return s0 + s1;
}

fn grad_noise3(p: vec3f) -> f32 {
    let fl = floor(p);
    let i = vec3<i32>(fl);
    let f = p - fl;
    let w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);

    let n000 = grad3_dot(i + vec3<i32>(0, 0, 0), f - vec3f(0.0, 0.0, 0.0));
    let n100 = grad3_dot(i + vec3<i32>(1, 0, 0), f - vec3f(1.0, 0.0, 0.0));
    let n010 = grad3_dot(i + vec3<i32>(0, 1, 0), f - vec3f(0.0, 1.0, 0.0));
    let n110 = grad3_dot(i + vec3<i32>(1, 1, 0), f - vec3f(1.0, 1.0, 0.0));
    let n001 = grad3_dot(i + vec3<i32>(0, 0, 1), f - vec3f(0.0, 0.0, 1.0));
    let n101 = grad3_dot(i + vec3<i32>(1, 0, 1), f - vec3f(1.0, 0.0, 1.0));
    let n011 = grad3_dot(i + vec3<i32>(0, 1, 1), f - vec3f(0.0, 1.0, 1.0));
    let n111 = grad3_dot(i + vec3<i32>(1, 1, 1), f - vec3f(1.0, 1.0, 1.0));

    let nx00 = mix(n000, n100, w.x);
    let nx10 = mix(n010, n110, w.x);
    let nx01 = mix(n001, n101, w.x);
    let nx11 = mix(n011, n111, w.x);
    let nxy0 = mix(nx00, nx10, w.y);
    let nxy1 = mix(nx01, nx11, w.y);
    return clamp(mix(nxy0, nxy1, w.z) * 0.45 + 0.5, 0.0, 1.0);
}

fn rot3(p: vec3f) -> vec3f {
    return vec3f(
         0.80 * p.x - 0.60 * p.z,
         0.36 * p.x + 0.80 * p.y + 0.48 * p.z,
         0.48 * p.x - 0.60 * p.y + 0.64 * p.z,
    );
}

fn jet_combustion(p_in: vec3f) -> vec2f {
    var p = p_in;
    var billow = 0.0;
    var sheet = 0.0;
    let amps = array<f32, 3>(0.50, 0.32, 0.18);
    for (var i = 0; i < 3; i = i + 1) {
        let g = grad_noise3(p);
        let c = g * 2.0 - 1.0;
        let r = clamp(1.0 - sqrt(c * c + 0.03), 0.0, 1.0);
        let sr = r * r * (3.0 - 2.0 * r);
        let a = amps[i];
        billow = billow + g * a;
        sheet = sheet + sr * a;
        p = rot3(p * 2.06) + vec3f(7.9, 13.1, 5.3);
    }
    return vec2f(billow, sheet);
}

fn theme_fire_hdr(temp: f32, theme_mode: f32) -> vec3f {
    let t = clamp(temp, 0.0, 1.0);

    if (theme_mode > 0.5 && theme_mode < 1.5) {
        // Midnight — electric blue / cobalt / sapphire / cyan plasma jet.
        let c0 = vec3f(0.010, 0.032, 0.220);
        let c1 = vec3f(0.032, 0.220, 1.080);
        let c2 = vec3f(0.095, 0.680, 2.050);
        let c3 = vec3f(0.450, 1.680, 3.050);
        let c4 = vec3f(2.100, 3.300, 4.100);
        var col = mix(c0, c1, smoothstep(0.04, 0.28, t));
        col = mix(col, c2, smoothstep(0.26, 0.56, t));
        col = mix(col, c3, smoothstep(0.54, 0.82, t));
        col = mix(col, c4, smoothstep(0.82, 1.00, t));
        return col;
    }

    if (theme_mode >= 1.5) {
        // Paper — bold, high-contrast studio crimson -> deep vermilion -> molten copper-amber.
        let c0 = vec3f(0.180, 0.010, 0.014);
        let c1 = vec3f(0.760, 0.032, 0.018);
        let c2 = vec3f(1.380, 0.140, 0.016);
        let c3 = vec3f(2.050, 0.480, 0.040);
        let c4 = vec3f(2.750, 1.320, 0.260);
        var col = mix(c0, c1, smoothstep(0.04, 0.28, t));
        col = mix(col, c2, smoothstep(0.26, 0.56, t));
        col = mix(col, c3, smoothstep(0.54, 0.84, t));
        col = mix(col, c4, smoothstep(0.84, 1.00, t));
        return col;
    }

    // Graphite — photorealistic dragon hearth fire (rich scarlet/crimson tendrils + molten orange + gold core).
    let c0 = vec3f(0.120, 0.005, 0.001);
    let c1 = vec3f(0.860, 0.045, 0.003);
    let c2 = vec3f(1.850, 0.290, 0.010);
    let c3 = vec3f(2.750, 1.040, 0.085);
    let c4 = vec3f(3.650, 2.750, 1.250);
    var col = mix(c0, c1, smoothstep(0.04, 0.30, t));
    col = mix(col, c2, smoothstep(0.28, 0.58, t));
    col = mix(col, c3, smoothstep(0.56, 0.85, t));
    col = mix(col, c4, smoothstep(0.85, 1.00, t));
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
    if (u.is_srgb > 0.5) {
        return c;
    }
    return safe_pow3(c, 1.0 / 2.2);
}

fn srgb_to_linear(srgb: vec3f) -> vec3f {
    return safe_pow3(clamp(srgb, vec3f(0.0), vec3f(1.0)), 2.2);
}

fn hash21(p: vec2f) -> f32 {
    let h = dot(p, vec2f(127.1, 311.7));
    return fract(sin(h) * 43758.5453);
}

// Distance from point p to quadratic Bezier curve (p0, p1, p2) via 5-segment polyline approximation.
fn sd_seg(p: vec2f, a: vec2f, b: vec2f) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
    return length(pa - ba * h);
}

fn sample_jet(axial: f32, perp: f32, z: f32, max_len: f32, t: f32, power: f32) -> vec2f {
    if (axial < -0.02 || axial > max_len * 1.18) {
        return vec2f(0.0);
    }
    let un = clamp(axial / max(max_len, 0.08), 0.0, 1.25);

    let lift = -0.095 * safe_pow(un, 1.65);
    let wave = (sin(un * 9.5 - t * 14.5) * 0.016 + sin(un * 16.0 - t * 21.0) * 0.008)
        * smoothstep(0.05, 0.65, un);
    let dy = perp - lift - wave;

    let cone_r = (0.016 + axial * 0.215) * (1.0 - 0.34 * smoothstep(0.74, 1.18, un));
    let radial = length(vec2f(dy, z * 1.25));
    if (radial > cone_r * 1.75) {
        return vec2f(0.0);
    }

    let flow = vec3f(axial * 5.8 - t * 6.8, dy * 6.8 + t * 0.9, z * 6.0);
    let warp_n = grad_noise3(flow * 0.72 + vec3f(0.0, 3.1, 7.2)) - 0.5;
    let warp_y = grad_noise3(flow * 0.72 + vec3f(5.7, 1.3, 2.9)) - 0.5;
    let turb = jet_combustion(flow + vec3f(warp_n, warp_y, -warp_n) * (0.50 + 0.78 * un));

    let r_norm = radial / max(cone_r, 1e-4);
    let edge_jitter = (turb.x - 0.5) * 0.68 + (turb.y - 0.42) * 0.42;
    let shell = 1.0 - smoothstep(0.14, 1.04, r_norm - edge_jitter * smoothstep(0.02, 0.24, un));
    let nose_fade = smoothstep(-0.015, 0.032, axial);
    let tail_fade = 1.0 - smoothstep(0.76, 1.14, un + (0.5 - turb.x) * 0.26);

    // Carve swirling luminous flame-sheet ribbons inside the jet for rich photographic depth.
    let density = shell * nose_fade * tail_fade * (0.34 + 0.96 * turb.y * turb.y) * power;
    if (density <= 0.004) {
        return vec2f(0.0);
    }

    let core_heat = (1.0 - smoothstep(0.0, 0.78, r_norm)) * (1.0 - 0.48 * un);
    let nozzle_boost = (1.0 - smoothstep(0.0, 0.14, un)) * 0.34;
    let temp = clamp(0.16 + core_heat * 0.56 + turb.y * 0.38 + nozzle_boost, 0.0, 1.0);
    return vec2f(density, temp);
}

@fragment fn fragment(in: Vertex) -> @location(0) vec4f {
    let w = max(u.width, 1.0);
    let h = max(u.height, 1.0);
    let aspect = w / h;

    // ------------------------------------------------------------------
    // Pass A: Volumetric 3D Flamethrower + Shockwave + Swirling Embers
    // ------------------------------------------------------------------
    let p_h = vec2f((in.uv.x - u.snout_x) * aspect, in.uv.y - u.snout_y);
    let ca = cos(u.aim_rad);
    let sa = sin(u.aim_rad);
    let dir = vec2f(-ca, sa);
    let perp_dir = vec2f(sa, ca);

    let axial = dot(p_h, dir);
    let perp = dot(p_h, perp_dir);
    let dist_snout = length(p_h);

    var hdr = vec3f(0.0);
    var fire_alpha = 0.0;

    if (u.jet_power > 0.01) {
        let pilot = exp(-dist_snout * dist_snout * 520.0) * u.jet_power;
        let halo = exp(-dist_snout * dist_snout * 36.0) * 0.36 * u.jet_power;
        hdr = hdr + theme_fire_hdr(0.95, u.theme_mode) * pilot * 1.45
            + theme_fire_hdr(0.55, u.theme_mode) * halo;
        fire_alpha = clamp(fire_alpha + pilot * 0.92 + halo * 0.55, 0.0, 1.0);
    }

    if (u.shockwave > 0.001 && u.shockwave < 1.0) {
        let ring_r = mix(0.02, 0.44, safe_pow(u.shockwave, 0.72));
        let ring_w = mix(0.009, 0.0035, u.shockwave);
        let d_ring = abs(dist_snout - ring_r);
        let ring = exp(-(d_ring * d_ring) / max(ring_w * ring_w, 1e-6))
            * (1.0 - smoothstep(0.50, 1.0, u.shockwave));
        let hemi = smoothstep(-0.35, 0.35, axial / max(dist_snout, 1e-4));
        let ring_strength = ring * (0.35 + 0.65 * hemi) * 0.68;
        hdr = hdr + theme_fire_hdr(0.86, u.theme_mode) * ring_strength;
        fire_alpha = clamp(fire_alpha + ring_strength * 0.70, 0.0, 1.0);
    }

    let max_len = u.jet_reach * aspect * 0.76;
    if (u.jet_power > 0.01 && max_len > 0.02 && axial > -0.04 && axial < max_len * 1.22) {
        let bound_r = (0.03 + max(axial, 0.0) * 0.34) + 0.14;
        if (abs(perp + 0.05) < bound_r) {
            var trans = 1.0;
            var fire_hdr = vec3f(0.0);
            let slices = 10;
            for (var s = 0; s < slices; s = s + 1) {
                let z = (f32(s) + 0.5) / f32(slices) * 0.52 - 0.26;
                let sample = sample_jet(axial, perp, z, max_len, u.time, u.jet_power);
                if (sample.x > 0.004) {
                    let step_a = 1.0 - exp(-sample.x * 0.78);
                    let col = theme_fire_hdr(sample.y, u.theme_mode);
                    fire_hdr = fire_hdr + trans * col * step_a * 1.40;
                    trans = trans * (1.0 - step_a * 0.84);
                    if (trans < 0.04) {
                        break;
                    }
                }
            }
            let jet_a = clamp(1.0 - trans, 0.0, 1.0);
            hdr = hdr + fire_hdr;
            fire_alpha = clamp(fire_alpha + jet_a * (1.0 - fire_alpha * 0.5), 0.0, 1.0);
        }
    }

    if (u.ember_alpha > 0.01) {
        for (var layer = 0; layer < 2; layer = layer + 1) {
            let scale = select(13.0, 21.0, layer == 1);
            let speed_y = select(1.15, 1.75, layer == 1);
            let drift_x = select(0.55, 0.85, layer == 1);
            let ep = vec2f(
                in.uv.x * aspect * scale + u.time * drift_x + f32(layer) * 4.3,
                in.uv.y * scale + u.time * speed_y
            );
            let cell = floor(ep);
            let local = fract(ep);
            let rnd = hash21(cell + vec2f(f32(layer) * 19.7, 3.1));
            if (rnd > 0.62) {
                let rnd2 = hash21(cell + vec2f(7.3, 17.9));
                let cx = 0.2 + 0.6 * rnd2 + sin(u.time * 3.8 + rnd * 19.0) * 0.14;
                let cy = 0.2 + 0.6 * fract(rnd * 7.13);
                let d = length(local - vec2f(cx, cy));
                let radius = mix(0.035, 0.075, fract(rnd * 13.7));
                let spark = exp(-(d * d) / max(radius * radius, 1e-5));
                let twinkle = 0.55 + 0.45 * sin(u.time * 11.0 + rnd * 41.0);
                // Strict ascending smoothstep edges (W3C WGSL / SPIR-V / DX12 UB-free).
                let zone = 1.0 - smoothstep(0.65, 0.96, in.uv.x);
                let s_val = spark * twinkle * u.ember_alpha * zone * select(0.95, 0.65, layer == 1);
                if (s_val > 0.01) {
                    hdr = hdr + theme_fire_hdr(0.76 + 0.22 * rnd2, u.theme_mode) * s_val * 1.4;
                    fire_alpha = clamp(fire_alpha + s_val * 0.85, 0.0, 1.0);
                }
            }
        }
    }

    let fire_linear = aces_filmic(hdr);
    var out_rgb = encode_output(fire_linear);
    var out_a = clamp(fire_alpha, 0.0, 1.0);

    // ------------------------------------------------------------------
    // Pass B: High-Res Hero Trogdor Sprite + Dynamic Firelight Rim Glow
    //         Composited OVER the fire nozzle root so jaw/fang overlap cleanly!
    // ------------------------------------------------------------------
    // Inverse-transform viewport pixel into hero-local sprite UV [0..1]^2.
    let dp = vec2f((in.uv.x - u.hero_cx) * aspect, in.uv.y - u.hero_cy);
    let cr = cos(-u.hero_rot);
    let sr = sin(-u.hero_rot);
    let rot_p = vec2f(dp.x * cr - dp.y * sr, dp.x * sr + dp.y * cr);
    let unscaled = vec2f(
        rot_p.x / max(u.hero_w * u.hero_sx, 1e-4),
        rot_p.y / max(u.hero_h * u.hero_sy, 1e-4)
    );
    let hero_uv = unscaled + vec2f(0.48, 0.56);

    // Sample unconditionally for uniform control flow (WGSL textureSample rule!), mask by bounds.
    let tex_sample = textureSample(hero_tex, hero_sampler, clamp(hero_uv, vec2f(0.0), vec2f(1.0)));
    let in_sprite = hero_uv.x >= 0.0 && hero_uv.x <= 1.0 && hero_uv.y >= 0.0 && hero_uv.y <= 1.0;

    if (in_sprite && u.hero_alpha > 0.005) {
        let sa_hero = clamp(tex_sample.a * u.hero_alpha, 0.0, 1.0);
        if (sa_hero > 0.005) {
            // Hero texture is stored as Rgba8Unorm (sRGB values); convert to linear for lighting & target space.
            var hero_lin = srgb_to_linear(tex_sample.rgb);

            // Dynamic theme-matched firelight bounce illuminating Trogdor's snout & belly during blast!
            if (u.jet_power > 0.02) {
                let snout_bounce = exp(-dist_snout * dist_snout * 14.0) * u.jet_power;
                // Strict ascending smoothstep edges (W3C WGSL / SPIR-V / DX12 UB-free).
                let left_facing = 1.0 - smoothstep(0.10, 0.58, hero_uv.x);
                let luma_hero = dot(hero_lin, vec3f(0.299, 0.587, 0.114));
                // Keep jet-black comic ink crisp while lighting the emerald scales!
                let scale_mask = smoothstep(0.012, 0.06, luma_hero);
                let rim_col = aces_filmic(theme_fire_hdr(0.68, u.theme_mode));
                hero_lin = hero_lin + rim_col * snout_bounce * left_facing * scale_mask * 0.42;
            }

            let hero_enc = encode_output(hero_lin);
            // Porter-Duff src_over: hero over fire nozzle
            let inv_a = 1.0 - sa_hero;
            let combined_a = sa_hero + out_a * inv_a;
            if (combined_a > 1e-4) {
                out_rgb = (hero_enc * sa_hero + out_rgb * out_a * inv_a) / combined_a;
                out_a = combined_a;
            }
        }
    }

    // Victory bicep-pop comic motion-accent arcs inset comfortably beside his raised forearm & fist!
    if (u.flex_accent > 0.01) {
        let p_arc = hero_uv;
        let d1 = min(
            sd_seg(p_arc, vec2f(0.84, 0.04), vec2f(0.90, 0.09)),
            sd_seg(p_arc, vec2f(0.90, 0.09), vec2f(0.92, 0.17))
        );
        let d2 = min(
            sd_seg(p_arc, vec2f(0.89, 0.02), vec2f(0.95, 0.08)),
            sd_seg(p_arc, vec2f(0.95, 0.08), vec2f(0.97, 0.16))
        );
        let d = min(d1, d2);
        let stroke_a = (1.0 - smoothstep(0.005, 0.011, d)) * u.flex_accent;
        if (stroke_a > 0.01) {
            let arc_col = encode_output(aces_filmic(theme_fire_hdr(0.82, u.theme_mode)));
            let inv_a = 1.0 - stroke_a;
            let combined_a = stroke_a + out_a * inv_a;
            if (combined_a > 1e-4) {
                out_rgb = (arc_col * stroke_a + out_rgb * out_a * inv_a) / combined_a;
                out_a = combined_a;
            }
        }
    }

    if (out_a <= 0.002) {
        return vec4f(0.0);
    }

    return vec4f(out_rgb * out_a, out_a);
}
