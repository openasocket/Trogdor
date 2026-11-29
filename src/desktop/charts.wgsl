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

    // Start at 12 o'clock and sweep clockwise in screen UV space.
    var angle = atan2(p.x, -p.y);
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
    is_paper: u32,
    has_data: u32,
    width: f32,
    height: f32,
    _pad0: f32,
    _pad1: f32,
    accent: vec4f,
    line_color: vec4f,
    surface: vec4f,
    // 60 normalized samples in [0.0, 1.0] packed into 15 vec4f.
    samples: array<vec4f, 15>,
}

@group(0) @binding(0) var<uniform> area: AreaUniform;

fn sample_at(idx_in: i32) -> f32 {
    let n = i32(max(area.count, 1u));
    let idx = clamp(idx_in, 0, min(n - 1, 59));
    let v = area.samples[idx / 4];
    let lane = idx % 4;
    if (lane == 0) { return v.x; }
    if (lane == 1) { return v.y; }
    if (lane == 2) { return v.z; }
    return v.w;
}

// Monotone-clamped cubic Catmull-Rom interpolation prevents negative overshoot.
fn eval_curve(x_norm: f32) -> f32 {
    let n = i32(area.count);
    if (n <= 1) {
        return sample_at(0);
    }
    let pos = clamp(x_norm, 0.0, 1.0) * f32(n - 1);
    let i1 = i32(floor(pos));
    let t = fract(pos);

    let y0 = sample_at(i1 - 1);
    let y1 = sample_at(i1);
    let y2 = sample_at(i1 + 1);
    let y3 = sample_at(i1 + 2);

    let t2 = t * t;
    let t3 = t2 * t;
    let cr = 0.5 * (
        (2.0 * y1)
        + (-y0 + y2) * t
        + (2.0 * y0 - 5.0 * y1 + 4.0 * y2 - y3) * t2
        + (-y0 + 3.0 * y1 - 3.0 * y2 + y3) * t3
    );
    return clamp(cr, min(y1, y2) * 0.92, max(y1, y2));
}

@fragment fn fragment_area(in: Vertex) -> @location(0) vec4f {
    let w = max(area.width, 1.0);
    let h = max(area.height, 1.0);
    let uv = in.uv;
    let y = 1.0 - uv.y; // 0 at bottom, 1 at top
    let px_y = 1.0 / h;
    let px_x = 1.0 / w;

    // Subtle horizontal reference lines at 50% and 90% height (strict low < high smoothstep).
    let g50 = 1.0 - smoothstep(0.0, px_y * 1.1, abs(y - 0.46));
    let g90 = 1.0 - smoothstep(0.0, px_y * 1.1, abs(y - 0.88));
    let dash = step(0.45, fract(uv.x * w / 10.0));
    let grid_alpha = (g50 * 0.35 + g90 * 0.25) * dash;

    // Baseline rule at bottom.
    let base_line = 1.0 - smoothstep(0.0, px_y * 1.5, abs(y - 0.04));

    if (area.has_data == 0u) {
        let base_dash = step(0.35, fract(uv.x * w / 12.0));
        let alpha = max(grid_alpha * 0.5, base_line * base_dash * 0.7);
        return vec4f(area.line_color.rgb, clamp(alpha, 0.0, 1.0));
    }

    // Map curve into [0.05, 0.90] vertical band for crisp top headroom.
    let curve_val = eval_curve(uv.x);
    let curve_y = 0.05 + curve_val * 0.84;

    // Subtle micro-bar histogram silhouette behind the spline for exact bucket readability.
    let n_f = f32(max(area.count, 1u));
    let cell = uv.x * n_f;
    let cell_idx = i32(clamp(floor(cell), 0.0, min(n_f - 1.0, 59.0)));
    let cell_f = fract(cell);
    let bar_h = 0.05 + sample_at(cell_idx) * 0.84;
    let in_bar_x = smoothstep(0.08, 0.18, cell_f) * (1.0 - smoothstep(0.82, 0.92, cell_f));
    let in_bar_y = (1.0 - smoothstep(bar_h - px_y, bar_h + px_y, y)) * smoothstep(0.03, 0.05, y);
    let bar_mask = in_bar_x * in_bar_y * select(0.18, 0.22, area.is_paper != 0u);

    // Smooth translucent gradient fill under the spline curve.
    let under = (1.0 - smoothstep(curve_y - px_y * 1.2, curve_y + px_y * 1.2, y))
        * smoothstep(0.03, 0.05, y);
    let grad = pow(clamp((y - 0.04) / max(curve_y - 0.04, 0.05), 0.0, 1.0), 1.35);
    let fill_alpha = under * mix(0.04, select(0.34, 0.24, area.is_paper != 0u), grad);

    // Estimate curve slope for uniform-thickness anti-aliased stroke.
    let y_l = 0.05 + eval_curve(max(uv.x - px_x * 1.5, 0.0)) * 0.84;
    let y_r = 0.05 + eval_curve(min(uv.x + px_x * 1.5, 1.0)) * 0.84;
    let slope = (y_r - y_l) / max(3.0 * px_x, 1e-4) * (h / w);
    let dist_px = abs(y - curve_y) * h / sqrt(1.0 + slope * slope);

    let stroke = 1.0 - smoothstep(0.65, 2.15, dist_px);
    let halo = exp(-(dist_px * dist_px) * 0.08) * select(0.32, 0.10, area.is_paper != 0u);

    // Peak beacon dot aligned exactly with eval_curve's i / (n - 1) domain.
    let peak_x = select(0.5, f32(area.peak_idx) / max(n_f - 1.0, 1.0), area.count > 1u);
    let peak_y = 0.05 + sample_at(i32(area.peak_idx)) * 0.84;
    let pd = length(vec2f((uv.x - peak_x) * w, (y - peak_y) * h));
    let dot_core = 1.0 - smoothstep(2.4, 4.2, pd);
    let dot_ring = (1.0 - smoothstep(3.8, 7.5, pd)) * (1.0 - dot_core) * 0.45;

    var col = area.line_color.rgb;
    var alpha = max(grid_alpha, base_line * 0.55);

    let area_a = clamp(max(fill_alpha, bar_mask), 0.0, 1.0);
    col = mix(col, area.accent.rgb, smoothstep(0.0, 0.12, area_a));
    alpha = max(alpha, area_a);

    let bright = mix(area.accent.rgb, vec3f(1.0), select(0.24, 0.02, area.is_paper != 0u));
    let stroke_a = clamp(max(stroke, halo), 0.0, 1.0);
    col = mix(col, bright, stroke_a);
    alpha = max(alpha, stroke_a);

    let dot_col = mix(area.accent.rgb, vec3f(1.0), select(0.55, 0.08, area.is_paper != 0u));
    let dot_a = clamp(dot_core + dot_ring, 0.0, 1.0);
    col = mix(col, dot_col, dot_a);
    alpha = max(alpha, dot_a);

    return vec4f(clamp(col, vec3f(0.0), vec3f(1.0)), clamp(alpha, 0.0, 1.0));
}
