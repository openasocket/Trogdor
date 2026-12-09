struct DonutUniform {
    count: u32,
    is_paper: u32,
    width: f32,
    height: f32,
    bg_color: vec4f,
    track_color: vec4f,
    // Up to 6 segments: xyzw = rgba; shares packed in two vec4f (indices 0..5).
    colors: array<vec4f, 6>,
    shares_lo: vec4f,
    shares_hi: vec4f,
}

@group(0) @binding(0) var<uniform> u: DonutUniform;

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

fn get_share(i: u32) -> f32 {
    if (i == 0u) { return u.shares_lo.x; }
    if (i == 1u) { return u.shares_lo.y; }
    if (i == 2u) { return u.shares_lo.z; }
    if (i == 3u) { return u.shares_lo.w; }
    if (i == 4u) { return u.shares_hi.x; }
    return u.shares_hi.y;
}

@fragment fn fragment_donut(in: Vertex) -> @location(0) vec4f {
    let min_dim = max(min(u.width, u.height), 1.0);
    let aspect = vec2f(u.width / min_dim, u.height / min_dim);
    let p = (in.uv - 0.5) * 2.0 * aspect;
    let r = length(p);
    let aa = max(2.0 / min_dim, 0.002);

    let outer_r = 0.90;
    let inner_r = 0.58;
    let ring = (1.0 - smoothstep(outer_r - aa, outer_r + aa, r))
        * smoothstep(inner_r - aa, inner_r + aa, r);

    // Gaussian radial halo without negative-base pow (WGSL safe).
    let glow_d = (r - 0.74) * 5.2;
    let glow = exp(-(glow_d * glow_d)) * select(0.12, 0.03, u.is_paper != 0u);

    if (u.count == 0u) {
        if (ring <= 0.001) {
            return vec4f(0.0);
        }
        let angle = atan2(p.y, p.x);
        let dash = smoothstep(0.0, 0.12, sin(angle * 16.0));
        let col = mix(u.bg_color.rgb, u.track_color.rgb, 0.55 + 0.45 * dash);
        return vec4f(col, ring * 0.75);
    }

    // Start at 12 o'clock and sweep clockwise in screen UV space (guarded at origin).
    var angle = select(atan2(p.x, -p.y), 0.0, r < 1e-5);
    if (angle < 0.0) {
        angle = angle + 6.28318530718;
    }
    let frac = angle / 6.28318530718;

    let gap = select(0.006, 0.0, u.count <= 1u);
    var accum = 0.0;
    var seg_col = u.track_color.rgb;
    var seg_mask = 0.0;
    var matched = false;

    for (var i = 0u; i < 6u; i = i + 1u) {
        if (i >= u.count) {
            break;
        }
        let sh = max(get_share(i), 0.0);
        let end_a = accum + sh;
        if (!matched && frac >= accum && frac <= end_a + 0.0001) {
            matched = true;
            seg_col = u.colors[i].rgb;
            let dist_start = frac - accum;
            let dist_end = end_a - frac;
            let edge_aa = max(aa / max(r * 6.2831853, 0.2), 0.002);
            let cut_lo = smoothstep(gap * 0.5 - edge_aa, gap * 0.5 + edge_aa, dist_start);
            let cut_hi = smoothstep(gap * 0.5 - edge_aa, gap * 0.5 + edge_aa, dist_end);
            seg_mask = select(cut_lo * cut_hi, 1.0, u.count <= 1u || sh <= gap * 1.4);
        }
        accum = end_a;
    }

    // Subtle radial depth bevel + top specular highlight for sleek modern depth.
    let radial_t = clamp((r - inner_r) / max(outer_r - inner_r, 0.01), 0.0, 1.0);
    let bevel = 0.90 + 0.14 * sin(radial_t * 3.14159265);
    let top_sheen = (1.0 - smoothstep(-0.8, 0.4, p.y)) * select(0.05, 0.03, u.is_paper != 0u);
    let lit = clamp(seg_col * bevel + vec3f(top_sheen), vec3f(0.0), vec3f(1.0));

    let ring_col = mix(u.bg_color.rgb, lit, seg_mask);
    let glow_col = seg_col * glow * (1.0 - ring);
    let final_col = clamp(mix(glow_col, ring_col, ring), vec3f(0.0), vec3f(1.0));
    let alpha = clamp(max(ring, glow * 0.8), 0.0, 1.0);
    return vec4f(final_col, alpha);
}

struct AreaUniform {
    count: u32,
    peak_idx: u32,
    theme_mode: u32,
    has_data: u32,
    width: f32,
    height: f32,
    unobs_count: u32,
    viz_style: u32,
    convection_intensity: f32,
    time: f32,
    _pad0: f32,
    _pad1: f32,
    cool_color: vec4f,
    mid_color: vec4f,
    hot_color: vec4f,
    line_color: vec4f,
    // Up to 1,440 normalized samples in [0.0, 1.0] (24h x 60 1-minute buckets) packed into 360 vec4f.
    samples: array<vec4f, 360>,
}

@group(0) @binding(0) var<uniform> area: AreaUniform;

fn sample_at(idx_in: i32) -> f32 {
    let n = i32(clamp(area.count, 1u, 1440u));
    let idx = clamp(idx_in, 0, n - 1);
    let v = area.samples[idx / 4];
    let lane = idx % 4;
    if (lane == 0) { return v.x; }
    if (lane == 1) { return v.y; }
    if (lane == 2) { return v.z; }
    return v.w;
}

// Monotone Fritsch-Carlson cubic Hermite tangent prevents overshoot, undershoot,
// and hard clamping corners outside the plotted curve.
fn mono_slope(ym: f32, y0: f32, yp: f32) -> f32 {
    let d0 = y0 - ym;
    let d1 = yp - y0;
    if (d0 * d1 <= 0.0) {
        return 0.0;
    }
    let denom = d0 + d1;
    if (abs(denom) < 1e-6) {
        return 0.0;
    }
    return (2.0 * d0 * d1) / denom;
}

fn eval_curve(x_norm: f32) -> f32 {
    let n = i32(clamp(area.count, 1u, 1440u));
    if (n <= 1) {
        return sample_at(0);
    }
    if (n > 60 || area.viz_style == 1u || area.viz_style == 2u) {
        // High-density timeline (15s/1m/15m/1h/6h/1d) and discrete Bars/Lollipop:
        // use pixel-span max so no real spike is ever aliased away.
        let half_px = 0.55 / max(area.width, 1.0);
        let lo_f = clamp(x_norm - half_px, 0.0, 1.0) * f32(n - 1);
        let hi_f = clamp(x_norm + half_px, 0.0, 1.0) * f32(n - 1);
        let lo = clamp(i32(floor(lo_f)), 0, n - 1);
        let hi = clamp(i32(ceil(hi_f)), lo, n - 1);
        var best = sample_at(lo);
        let span = min(hi - lo, 16);
        for (var k = 1; k <= 16; k = k + 1) {
            if (k > span) {
                break;
            }
            best = max(best, sample_at(lo + k));
        }
        return best;
    }
    let pos = clamp(x_norm, 0.0, 1.0) * f32(n - 1);
    let i1 = min(i32(floor(pos)), max(n - 2, 0));
    let t = clamp(pos - f32(i1), 0.0, 1.0);

    let y0 = sample_at(i1 - 1);
    let y1 = sample_at(i1);
    let y2 = sample_at(i1 + 1);
    let y3 = sample_at(i1 + 2);

    let m1 = select(mono_slope(y0, y1, y2), y2 - y1, i1 == 0);
    let m2 = select(mono_slope(y1, y2, y3), y2 - y1, i1 >= n - 2);

    let t2 = t * t;
    let t3 = t2 * t;
    let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
    let h10 = t3 - 2.0 * t2 + t;
    let h01 = -2.0 * t3 + 3.0 * t2;
    let h11 = t3 - t2;

    let val = h00 * y1 + h10 * m1 + h01 * y2 + h11 * m2;
    return clamp(val, min(y1, y2), max(y1, y2));
}

// Theme-calibrated cool-to-fire-hot thermal ramp:
// low values render cool; higher burn rises smoothly into fiery theme flame tones.
fn thermal_color(heat_in: f32, is_paper: bool) -> vec3f {
    let h = clamp(heat_in, 0.0, 1.0);
    var col = mix(area.cool_color.rgb, area.mid_color.rgb, smoothstep(0.06, 0.52, h));
    col = mix(col, area.hot_color.rgb, smoothstep(0.48, 0.88, h));
    // Incandescent flame-tip highlight on high peaks (restrained on light Paper for contrast).
    let peak_glow = smoothstep(0.80, 1.00, h) * select(0.42, 0.10, is_paper);
    let flare_tip = select(vec3f(1.0, 0.96, 0.86), vec3f(0.98, 0.62, 0.14), is_paper);
    return clamp(mix(col, flare_tip, peak_glow), vec3f(0.0), vec3f(1.0));
}

fn chart_hash21(q: vec2f) -> f32 {
    var p3 = fract(vec3f(q.x, q.y, q.x) * 0.1031);
    p3 = p3 + dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn chart_noise(q: vec2f) -> f32 {
    let i = floor(q);
    let f = fract(q);
    let u_w = f * f * (3.0 - 2.0 * f);
    let a = chart_hash21(i + vec2f(0.0, 0.0));
    let b = chart_hash21(i + vec2f(1.0, 0.0));
    let c = chart_hash21(i + vec2f(0.0, 1.0));
    let d = chart_hash21(i + vec2f(1.0, 1.0));
    return mix(mix(a, b, u_w.x), mix(c, d, u_w.x), u_w.y);
}

// Subtle rising thermal heat-shimmer (.x) and crisp rising spark motes (.y) strictly inside
// the active upper fill region beneath curve_y, preserving gridlines, axes, and text legibility.
fn chart_convection(
    uv: vec2f,
    y: f32,
    curve_y: f32,
    curve_val: f32,
    w: f32,
    h: f32,
    t: f32,
    intensity: f32,
) -> vec2f {
    if (!(intensity > 0.001) || curve_val <= 0.04 || y > curve_y || y < 0.082) {
        return vec2f(0.0);
    }
    let depth_px = max((curve_y - y) * h, 0.0);
    let col_h_px = max((curve_y - 0.08) * h, 1.0);
    let band_span = min(col_h_px * 0.85, 34.0);
    let base_fade = smoothstep(0.08, 0.105, y);
    let top_band = exp(-depth_px / max(band_span * 0.52, 6.0)) * base_fade;
    let heat_gate = smoothstep(0.05, 0.42, curve_val);

    // Faint upward heat-shimmer inside the upper crest zone.
    let n_uv = vec2f(uv.x * w * 0.055, y * h * 0.085 - t * 2.4);
    let wave = chart_noise(n_uv) * 0.65 + chart_noise(n_uv * 2.07 + vec2f(5.7, 3.1)) * 0.35;
    let shimmer = max(wave - 0.48, 0.0) * 1.92 * top_band * heat_gate * intensity;

    // Crisp rising thermal spark motes in 2 bounded pixel-cell layers (O(1) per fragment).
    let px_x = uv.x * w;
    let cell_w = 22.0;
    let base_cell = floor(px_x / cell_w);
    let rise_span = min(col_h_px * 0.78, 30.0);
    var motes = 0.0;
    for (var layer = 0; layer < 2; layer = layer + 1) {
        let fl = f32(layer);
        let speed = select(0.42, 0.62, layer == 1);
        for (var dx = -1; dx <= 1; dx = dx + 1) {
            let cell_id = base_cell + f32(dx);
            let seed0 = chart_hash21(vec2f(cell_id * 1.37 + fl * 19.3, 7.1 + fl * 3.7));
            let cycle = t * (speed + 0.28 * seed0) + seed0 * 5.3 + cell_id * 0.29;
            let phase = fract(cycle);
            let gen = floor(cycle);

            let lane_x = (cell_id + 0.22 + 0.56 * chart_hash21(vec2f(cell_id + 3.1, gen * 4.7 + fl * 11.0))) * cell_w;
            let sway_x = sin(phase * 7.5 + cell_id * 2.3 + t * 1.9) * 3.2 * phase;
            let mx = lane_x + sway_x;
            let my_px = curve_y * h - (1.0 - phase) * rise_span - 1.5;

            let d_px = length(vec2f(px_x - mx, y * h - my_px));
            let radius = select(1.35, 1.05, layer == 1);
            let life = smoothstep(0.06, 0.24, phase) * (1.0 - smoothstep(0.72, 0.98, phase));
            let twinkle = 0.72 + 0.28 * sin(t * 10.5 + cell_id * 4.1 + gen * 2.9);
            motes = motes + exp(-(d_px * d_px) / max(radius * radius, 0.5)) * life * twinkle;
        }
    }
    let mote_e = clamp(motes, 0.0, 1.0) * heat_gate * intensity * base_fade;
    return vec2f(clamp(shimmer, 0.0, 1.0), mote_e);
}

@fragment fn fragment_area(in: Vertex) -> @location(0) vec4f {
    let w = max(area.width, 1.0);
    let h = max(area.height, 1.0);
    let uv = in.uv;
    let y = 1.0 - uv.y; // 0 at bottom, 1 at top
    let px_y = 1.0 / h;
    let px_x = 1.0 / w;
    let is_paper = area.theme_mode == 2u;

    // Subtle horizontal reference lines aligned symmetrically to 0%, 50%, and 100% of curve band [0.08, 0.92].
    let g50 = 1.0 - smoothstep(0.0, px_y * 1.1, abs(y - 0.50));
    let g100 = 1.0 - smoothstep(0.0, px_y * 1.1, abs(y - 0.92));
    let dash = step(0.45, fract(uv.x * w / 10.0));
    let grid_alpha = (g50 * 0.28 + g100 * 0.22) * dash;

    // Baseline rule at 0% (y = 0.08).
    let base_line = 1.0 - smoothstep(0.0, px_y * 1.4, abs(y - 0.08));

    if (area.has_data == 0u) {
        let base_dash = step(0.35, fract(uv.x * w / 12.0));
        let alpha = max(grid_alpha * 0.5, base_line * base_dash * 0.7);
        return vec4f(area.line_color.rgb, clamp(alpha, 0.0, 1.0));
    }

    // Map values into symmetric [0.08, 0.92] vertical band matching Y-axis labels at any height.
    let curve_val = eval_curve(uv.x);
    let curve_y = 0.08 + curve_val * 0.84;

    if (area.viz_style == 1u || area.viz_style == 2u) {
        // High-density GPU Bars (1u) or Lollipop (2u) across every timeframe resolution.
        let n_f = f32(clamp(area.count, 1u, 1440u));
        let px_per_bucket = w / max(n_f, 1.0);
        let cell_f = fract(clamp(uv.x, 0.0, 0.999999) * n_f);
        // Add a subtle crisp bar gutter only when buckets are wider than ~3.5px;
        // packed dense series (like 1,440 24h buckets) stay continuous.
        let gutter_mask = select(
            1.0,
            smoothstep(0.0, 0.14, cell_f) * (1.0 - smoothstep(0.86, 1.0, cell_f)),
            px_per_bucket >= 3.5 && area.viz_style == 1u,
        );
        let stem_mask = select(
            1.0,
            smoothstep(0.28, 0.44, cell_f) * (1.0 - smoothstep(0.56, 0.72, cell_f)),
            px_per_bucket >= 3.5 && area.viz_style == 2u,
        );
        let above_base = smoothstep(0.072, 0.082, y);
        let below_top = 1.0 - smoothstep(curve_y - px_y * 0.8, curve_y + px_y * 0.8, y);
        let in_bar = above_base * below_top * select(0.0, 1.0, curve_val > 0.001) * gutter_mask * stem_mask;
        let abs_heat = clamp((y - 0.08) / 0.84, 0.0, 1.0);
        let bar_col = thermal_color(clamp(abs_heat * 0.72 + curve_val * 0.35, 0.0, 1.0), is_paper);
        let cap = (1.0 - smoothstep(0.0, px_y * select(1.8, 3.2, area.viz_style == 2u), abs(y - curve_y)))
            * select(0.0, 1.0, curve_val > 0.002)
            * gutter_mask;
        let cap_col = mix(thermal_color(curve_val, is_paper), vec3f(1.0, 0.97, 0.90), select(0.28, 0.04, is_paper));
        let bar_alpha = in_bar * select(select(0.86, 0.78, is_paper), select(0.46, 0.40, is_paper), area.viz_style == 2u);

        var col = area.line_color.rgb;
        var alpha = max(grid_alpha, base_line * 0.50);
        col = mix(col, bar_col, smoothstep(0.0, 0.12, bar_alpha));
        alpha = max(alpha, bar_alpha);
        if (area.convection_intensity > 0.001) {
            let conv = chart_convection(
                uv,
                y,
                curve_y,
                curve_val,
                w,
                h,
                area.time,
                area.convection_intensity,
            );
            let shim_a = conv.x * in_bar * select(0.18, 0.11, is_paper);
            let mote_a = conv.y * in_bar * select(0.52, 0.34, is_paper);
            let hot_tint = mix(
                thermal_color(clamp(curve_val + 0.22, 0.0, 1.0), is_paper),
                select(vec3f(1.0, 0.96, 0.86), vec3f(0.96, 0.56, 0.14), is_paper),
                select(0.45, 0.18, is_paper),
            );
            col = mix(col, hot_tint, clamp(shim_a + mote_a, 0.0, 0.65));
            alpha = max(alpha, clamp(shim_a * 0.75 + mote_a * 0.85, 0.0, 1.0));
        }
        col = mix(col, cap_col, cap);
        alpha = max(alpha, cap);

        // Softly dim pre-history unobserved prefix so Bars/Lollipop never pretend missing history is measured 0.
        if (area.unobs_count > 0u && area.count > 1u) {
            let cutoff_x = (f32(area.unobs_count) - 0.5) / max(n_f - 1.0, 1.0);
            if (uv.x < cutoff_x) {
                let unobs_dash = step(0.42, fract(uv.x * w / 8.0));
                col = mix(area.line_color.rgb, col, 0.28);
                alpha = max(grid_alpha * 0.45, min(alpha * 0.35, 0.40) * unobs_dash);
            }
        }

        let peak_x = select(0.5, f32(area.peak_idx) / max(n_f - 1.0, 1.0), area.count > 1u);
        let peak_y = 0.08 + sample_at(i32(area.peak_idx)) * 0.84;
        let pd = length(vec2f((uv.x - peak_x) * w, (y - peak_y) * h));
        let dot_core = 1.0 - smoothstep(2.2, 3.8, pd);
        let dot_ring = (1.0 - smoothstep(3.4, 7.0, pd)) * (1.0 - dot_core) * 0.48;
        let dot_col = mix(thermal_color(1.0, is_paper), vec3f(1.0), select(0.52, 0.08, is_paper));
        let dot_a = clamp(dot_core + dot_ring, 0.0, 1.0);
        col = mix(col, dot_col, dot_a);
        alpha = max(alpha, dot_a);
        return vec4f(clamp(col, vec3f(0.0), vec3f(1.0)), clamp(alpha, 0.0, 1.0));
    }

    // Pure under-curve thermal fill — strictly bounded beneath the spline (ZERO bars or 90-deg boxes).
    let under = (1.0 - smoothstep(curve_y - px_y * 1.1, curve_y + px_y * 0.6, y))
        * smoothstep(0.065, 0.08, y);
    let rel_h = clamp((y - 0.07) / max(curve_y - 0.07, 0.04), 0.0, 1.0);
    let abs_heat = clamp((y - 0.08) / 0.84, 0.0, 1.0);
    // Blend absolute vertical elevation (cool bottom -> fiery top) with local crest heat.
    let fill_heat = clamp(abs_heat * 0.82 + curve_val * rel_h * 0.28, 0.0, 1.0);
    let fill_col = thermal_color(fill_heat, is_paper);
    let fill_grad = select(0.0, pow(max(rel_h, 1e-6), 1.25), rel_h > 0.0);
    let fill_alpha = under * mix(0.06, select(0.42, 0.26, is_paper), fill_grad)
        * mix(0.70, 1.12, curve_val);

    // Estimate curve slope for uniform-thickness anti-aliased stroke.
    let y_l = 0.08 + eval_curve(max(uv.x - px_x * 1.25, 0.0)) * 0.84;
    let y_r = 0.08 + eval_curve(min(uv.x + px_x * 1.25, 1.0)) * 0.84;
    let slope = (y_r - y_l) / max(2.5 * px_x, 1e-4) * (h / w);
    let clamped_slope = clamp(slope, -4.5, 4.5);
    let dist_px = abs(y - curve_y) * h / sqrt(1.0 + clamped_slope * clamped_slope);

    let stroke = (1.0 - smoothstep(0.75, 2.05, dist_px)) * smoothstep(0.072, 0.082, y);
    // Smooth flame-flare glow hugged tightly to the plotted curve (clamped slope + upper
    // bound prevents any vertical flare streak above sharp cliffs).
    let halo_slope = clamp(slope, -1.6, 1.6);
    let halo_dist = abs(y - curve_y) * h / sqrt(1.0 + halo_slope * halo_slope);
    let upper_cap = 1.0 - smoothstep(curve_y + px_y * 1.5, curve_y + px_y * 7.5, y);
    let flare_strength = mix(0.14, 0.42, smoothstep(0.25, 0.95, curve_val))
        * select(1.0, 0.34, is_paper);
    let inside_bias = select(0.45, 1.0, y <= curve_y);
    let halo = exp(-(halo_dist * halo_dist) * 0.11) * flare_strength * inside_bias * upper_cap
        * smoothstep(0.065, 0.085, y);

    let line_col = thermal_color(curve_val, is_paper);
    let bright_line = mix(
        line_col,
        vec3f(1.0, 0.97, 0.90),
        select(0.16 + 0.20 * smoothstep(0.65, 1.0, curve_val), 0.02, is_paper),
    );

    // Peak beacon dot aligned exactly with eval_curve's i / (n - 1) domain.
    let n_f = f32(clamp(area.count, 1u, 1440u));
    let peak_x = select(0.5, f32(area.peak_idx) / max(n_f - 1.0, 1.0), area.count > 1u);
    let peak_y = 0.08 + sample_at(i32(area.peak_idx)) * 0.84;
    let pd = length(vec2f((uv.x - peak_x) * w, (y - peak_y) * h));
    let dot_core = 1.0 - smoothstep(2.2, 3.8, pd);
    let dot_ring = (1.0 - smoothstep(3.4, 7.0, pd)) * (1.0 - dot_core) * 0.48;

    var col = area.line_color.rgb;
    var alpha = max(grid_alpha, base_line * 0.50);

    let area_a = clamp(fill_alpha, 0.0, 1.0);
    col = mix(col, fill_col, smoothstep(0.0, 0.10, area_a));
    alpha = max(alpha, area_a);

    if (area.convection_intensity > 0.001) {
        let conv = chart_convection(
            uv,
            y,
            curve_y,
            curve_val,
            w,
            h,
            area.time,
            area.convection_intensity,
        );
        let shim_a = conv.x * under * select(0.18, 0.11, is_paper);
        let mote_a = conv.y * under * select(0.54, 0.36, is_paper);
        let hot_tint = mix(
            thermal_color(clamp(curve_val + 0.22, 0.0, 1.0), is_paper),
            select(vec3f(1.0, 0.96, 0.86), vec3f(0.96, 0.56, 0.14), is_paper),
            select(0.48, 0.18, is_paper),
        );
        col = mix(col, hot_tint, clamp(shim_a + mote_a, 0.0, 0.68));
        alpha = max(alpha, clamp(shim_a * 0.70 + mote_a * 0.82, 0.0, 1.0));
    }

    let flare_a = clamp(halo, 0.0, 1.0);
    col = mix(col, line_col, flare_a * 0.85);
    alpha = max(alpha, flare_a);

    let stroke_a = clamp(stroke, 0.0, 1.0);
    col = mix(col, bright_line, stroke_a);
    alpha = max(alpha, stroke_a);

    // Softly dim pre-history unobserved prefix so Area never pretends missing history is measured 0.
    if (area.unobs_count > 0u && area.count > 1u) {
        let cutoff_x = (f32(area.unobs_count) - 0.5) / max(n_f - 1.0, 1.0);
        if (uv.x < cutoff_x) {
            let unobs_dash = step(0.42, fract(uv.x * w / 8.0));
            col = mix(area.line_color.rgb, col, 0.28);
            alpha = max(grid_alpha * 0.45, min(alpha * 0.35, 0.40) * unobs_dash);
        }
    }

    let peak_col = thermal_color(1.0, is_paper);
    let dot_col = mix(peak_col, vec3f(1.0), select(0.52, 0.08, is_paper));
    let dot_a = clamp(dot_core + dot_ring, 0.0, 1.0);
    col = mix(col, dot_col, dot_a);
    alpha = max(alpha, dot_a);

    return vec4f(clamp(col, vec3f(0.0), vec3f(1.0)), clamp(alpha, 0.0, 1.0));
}
