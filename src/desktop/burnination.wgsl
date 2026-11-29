// Trogdor 1M+ tok/min Burnination Splash:
// Pass A: Real-time 2D GPU Navier-Stokes fluid flamethrower rendered via Planckian Blackbody T^4
//         with sharp zero-halo cutoff, razor-tight jaw ignition core, shockwave ring, and embers.
// Pass B: High-res transparent Hero Trogdor sprite composited OVER nozzle root with dynamic
//         firelight rim bounce on emerald scales + Act 3 comic bicep-flex motion arcs.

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
@group(0) @binding(3) var fluid_tex: texture_2d<f32>;
@group(0) @binding(4) var fluid_sampler: sampler;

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

fn planck_blackbody_hdr(temp_norm: f32) -> vec3f {
    let t_k = clamp(temp_norm * 2050.0, 1.0, 3600.0);
    let cx = (0.860117757 + 1.54118254e-4 * t_k + 1.28641212e-7 * t_k * t_k)
        / (1.0 + 8.42420235e-4 * t_k + 7.08145163e-7 * t_k * t_k);
    let cy = (0.317398726 + 4.22806245e-5 * t_k + 4.20481691e-8 * t_k * t_k)
        / (1.0 - 2.89741816e-5 * t_k + 1.61456053e-7 * t_k * t_k);

    let d = max(2.0 * cx - 8.0 * cy + 4.0, 1e-4);
    let xyz = vec3f(3.0 * cx / d, 2.0 * cy / d, 1.0 - (3.0 * cx + 2.0 * cy) / d);
    let xy_norm = vec3f(xyz.x / max(xyz.y, 1e-4), 1.0, xyz.z / max(xyz.y, 1e-4));

    let rgb = mat3x3<f32>(
        vec3f( 3.2406, -0.9689,  0.0557),
        vec3f(-1.5372,  1.8758, -0.2040),
        vec3f(-0.4986,  0.0415,  1.0570),
    ) * xy_norm;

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
        // Dre-Synth — cyber-plasma dragon fire (deep violet -> hot magenta -> electric cyan -> neon mint -> white-cyan core).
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
        // Pedurple — royal ultraviolet dragon fire (indigo-plum -> #9146FF -> bright violet -> orchid -> lavender-white core).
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

    // Graphite — pure physical Planckian blackbody dragon fire!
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

fn sd_seg(p: vec2f, a: vec2f, b: vec2f) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
    return length(pa - ba * h);
}

@fragment fn fragment(in: Vertex) -> @location(0) vec4f {
    let w = max(u.width, 1.0);
    let h = max(u.height, 1.0);
    let aspect = w / h;

    // Sample both textures unconditionally for uniform control flow (WGSL textureSample rule!).
    let fluid_uv = vec2f(clamp(in.uv.x, 0.0, 1.0), clamp(1.0 - in.uv.y, 0.0, 1.0));
    let fluid = textureSample(fluid_tex, fluid_sampler, fluid_uv);

    let dp_hero = vec2f((in.uv.x - u.hero_cx) * aspect, in.uv.y - u.hero_cy);
    let cr = cos(-u.hero_rot);
    let sr = sin(-u.hero_rot);
    let rot_p = vec2f(dp_hero.x * cr - dp_hero.y * sr, dp_hero.x * sr + dp_hero.y * cr);
    let unscaled = vec2f(
        rot_p.x / max(u.hero_w * u.hero_sx, 1e-4),
        rot_p.y / max(u.hero_h * u.hero_sy, 1e-4),
    );
    let hero_uv = unscaled + vec2f(0.48, 0.56);
    let tex_sample = textureSample(hero_tex, hero_sampler, clamp(hero_uv, vec2f(0.0), vec2f(1.0)));

    // ------------------------------------------------------------------
    // Pass A: Real 2D GPU Navier-Stokes Flamethrower + Tight Ignition Core + Embers
    // ------------------------------------------------------------------
    let p_h = vec2f((in.uv.x - u.snout_x) * aspect, in.uv.y - u.snout_y);
    let ca = cos(u.aim_rad);
    let sa = sin(u.aim_rad);
    let dir = vec2f(-ca, sa);
    let axial = dot(p_h, dir);
    let dist_snout = length(p_h);

    var hdr = vec3f(0.0);
    var fire_alpha = 0.0;

    // 1. Simulated Navier-Stokes fire field: crisp blackbody tongues, ZERO milky smoke halo!
    let temp = max(fluid.x, 0.0);
    let fuel = max(fluid.y, 0.0);
    let eff_temp = temp + fuel * 0.24;
    let fuel_vis = (exp(6.5 * fuel) - exp(-6.5 * fuel)) / (exp(6.5 * fuel) + exp(-6.5 * fuel));
    let thermal_vis = smoothstep(0.16, 0.38, eff_temp);
    let sim_vis = clamp(max(thermal_vis, fuel_vis * smoothstep(0.10, 0.28, temp)), 0.0, 1.0);
    // Clean fadeout during Act 3 finale so lingering embers clear smoothly.
    let global_fade = 1.0 - smoothstep(4.85, 5.55, u.time);
    let jet_vis = sim_vis * global_fade;
    if (jet_vis > 0.004) {
        hdr = hdr + theme_blackbody_hdr(eff_temp, u.theme_mode) * jet_vis;
        fire_alpha = clamp(max(fire_alpha, jet_vis * 0.98), 0.0, 1.0);
    }

    // 2. Razor-tight jaw ignition core (NO blurry white flashlight halo!).
    if (u.jet_power > 0.01) {
        let tight_core = exp(-dist_snout * dist_snout * 1850.0) * u.jet_power;
        let forward_mask = smoothstep(-0.015, 0.025, axial);
        let ign = tight_core * (0.35 + 0.65 * forward_mask);
        if (ign > 0.01) {
            hdr = hdr + theme_blackbody_hdr(1.38, u.theme_mode) * ign * 1.1;
            fire_alpha = clamp(max(fire_alpha, ign * 0.95), 0.0, 1.0);
        }
    }

    // 3. Crisp ignition heat-ring shockwave on Act 1 blast start.
    if (u.shockwave > 0.001 && u.shockwave < 1.0) {
        let ring_r = mix(0.02, 0.42, safe_pow(u.shockwave, 0.72));
        let ring_w = mix(0.007, 0.0028, u.shockwave);
        let d_ring = abs(dist_snout - ring_r);
        let ring = exp(-(d_ring * d_ring) / max(ring_w * ring_w, 1e-6))
            * (1.0 - smoothstep(0.45, 1.0, u.shockwave));
        let hemi = smoothstep(-0.35, 0.35, axial / max(dist_snout, 1e-4));
        let ring_strength = ring * (0.30 + 0.70 * hemi) * 0.62;
        if (ring_strength > 0.01) {
            hdr = hdr + theme_blackbody_hdr(1.18, u.theme_mode) * ring_strength;
            fire_alpha = clamp(fire_alpha + ring_strength * 0.72, 0.0, 1.0);
        }
    }

    // 4. Crisp swirling micro-ember sparks across the burn zone.
    if (u.ember_alpha > 0.01) {
        for (var layer = 0; layer < 2; layer = layer + 1) {
            let scale = select(14.0, 22.0, layer == 1);
            let speed_y = select(1.15, 1.75, layer == 1);
            let drift_x = select(0.55, 0.85, layer == 1);
            let ep = vec2f(
                in.uv.x * aspect * scale + u.time * drift_x + f32(layer) * 4.3,
                in.uv.y * scale + u.time * speed_y,
            );
            let cell = floor(ep);
            let local = fract(ep);
            let rnd = hash21(cell + vec2f(f32(layer) * 19.7, 3.1));
            if (rnd > 0.66) {
                let rnd2 = hash21(cell + vec2f(7.3, 17.9));
                let cx = 0.2 + 0.6 * rnd2 + sin(u.time * 3.8 + rnd * 19.0) * 0.14;
                let cy = 0.2 + 0.6 * fract(rnd * 7.13);
                let d = length(local - vec2f(cx, cy));
                let radius = mix(0.026, 0.056, fract(rnd * 13.7));
                let spark = exp(-(d * d) / max(radius * radius, 1e-5));
                let twinkle = 0.55 + 0.45 * sin(u.time * 11.0 + rnd * 41.0);
                let zone = 1.0 - smoothstep(0.65, 0.96, in.uv.x);
                let s_val = spark * twinkle * u.ember_alpha * zone * select(0.92, 0.62, layer == 1);
                if (s_val > 0.01) {
                    hdr = hdr + theme_blackbody_hdr(0.95 + 0.35 * rnd2, u.theme_mode) * s_val * 1.25;
                    fire_alpha = clamp(fire_alpha + s_val * 0.88, 0.0, 1.0);
                }
            }
        }
    }

    let fire_linear = aces_filmic(hdr);
    var out_rgb = encode_output(fire_linear);
    var out_a = clamp(fire_alpha, 0.0, 1.0);

    // ------------------------------------------------------------------
    // Pass B: High-Res Hero Trogdor Sprite + Dynamic Firelight Rim Bounce
    // ------------------------------------------------------------------
    let in_sprite = hero_uv.x >= 0.0 && hero_uv.x <= 1.0 && hero_uv.y >= 0.0 && hero_uv.y <= 1.0;

    if (in_sprite && u.hero_alpha > 0.005) {
        let sa_hero = clamp(tex_sample.a * u.hero_alpha, 0.0, 1.0);
        if (sa_hero > 0.005) {
            var hero_lin = srgb_to_linear(tex_sample.rgb);

            if (u.jet_power > 0.02) {
                let snout_bounce = exp(-dist_snout * dist_snout * 16.0) * u.jet_power;
                let left_facing = 1.0 - smoothstep(0.10, 0.58, hero_uv.x);
                let luma_hero = dot(hero_lin, vec3f(0.299, 0.587, 0.114));
                let scale_mask = smoothstep(0.012, 0.06, luma_hero);
                let rim_col = aces_filmic(theme_blackbody_hdr(0.92, u.theme_mode));
                hero_lin = hero_lin + rim_col * snout_bounce * left_facing * scale_mask * 0.44;
            }

            let hero_enc = encode_output(hero_lin);
            let inv_a = 1.0 - sa_hero;
            let combined_a = sa_hero + out_a * inv_a;
            if (combined_a > 1e-4) {
                out_rgb = (hero_enc * sa_hero + out_rgb * out_a * inv_a) / combined_a;
                out_a = combined_a;
            }
        }
    }

    // Victory bicep-pop comic motion-accent arcs inset beside his raised forearm & fist!
    if (u.flex_accent > 0.01) {
        let p_arc = hero_uv;
        let d1 = min(
            sd_seg(p_arc, vec2f(0.84, 0.04), vec2f(0.90, 0.09)),
            sd_seg(p_arc, vec2f(0.90, 0.09), vec2f(0.92, 0.17)),
        );
        let d2 = min(
            sd_seg(p_arc, vec2f(0.89, 0.02), vec2f(0.95, 0.08)),
            sd_seg(p_arc, vec2f(0.95, 0.08), vec2f(0.97, 0.16)),
        );
        let d = min(d1, d2);
        let stroke_a = (1.0 - smoothstep(0.005, 0.011, d)) * u.flex_accent;
        if (stroke_a > 0.01) {
            let arc_col = encode_output(aces_filmic(theme_blackbody_hdr(1.08, u.theme_mode)));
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
