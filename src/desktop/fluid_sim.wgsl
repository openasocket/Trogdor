// Shared 2D Eulerian Navier-Stokes + Vorticity Confinement + MacCormack Advection +
// Implicit Stefan-Boltzmann T^4 Cooling GPU compute kernels for Trogdor fire.
//
// Portability (INV-FIRE-01):
//   - Write-only rgba16float storage textures ping-ponged with linear-sampled texture_2d<f32>.
//   - Write-only r32float storage textures for Jacobi pressure read via textureLoad only (no float32-filterable).
//   - Coordinate convention: gy = 0 is the FLOOR (bottom), gy = height - 1 is the CEILING (top); +y is UP.

struct SimParams {
    width: u32,
    height: u32,
    mode: u32,          // 0 = Hearth (Usage card), 1 = Flamethrower (Burnination splash)
    step_index: u32,

    dt: f32,
    time: f32,
    intensity: f32,     // 0..1 hearth intensity or flamethrower jet_power
    buoyancy: f32,

    vorticity_eps: f32,
    cooling_k: f32,     // Stefan-Boltzmann radiative cooling rate
    fuel_burn: f32,     // fuel combustion rate per second
    vel_damping: f32,   // per-step velocity retention

    emitter_x: f32,     // normalized [0..1] in sim coords (x left->right)
    emitter_y: f32,     // normalized [0..1] in sim coords (y bottom->top)
    dir_x: f32,         // unit jet aim x (sim coords)
    dir_y: f32,         // unit jet aim y (sim coords, +y = up)

    jet_speed: f32,     // cells/sec nozzle velocity for mode=1
    jet_radius: f32,    // normalized nozzle radius for mode=1
    shockwave: f32,     // 0..1 ignition burst impulse
    curl_noise: f32,    // turbulent micro-vorticity injection strength

    // Bytes 80..96: Swept invisible-stick capsule endpoints in sim UV [0..1]x[0..1] (y=0 floor, y=1 top)
    stick_x: f32,
    stick_y: f32,
    prev_stick_x: f32,
    prev_stick_y: f32,

    // Bytes 96..112: Stick velocity (cells/sec, +y UP), isotropic radius (sim-Y UV), active weight
    stick_vx: f32,
    stick_vy: f32,
    stick_radius: f32,
    stick_active: f32,

    // Bytes 112..128: Interactive mouse-click "blowing on flames" air-jet envelope [0..1] & radius
    blow_strength: f32,
    blow_radius: f32,
    _pad0: f32,
    _pad1: f32,

    // Bytes 128..144: 3D ambient wind airflow vector (direction breeze blows TOWARD, scaled by strength)
    wind_x: f32,
    wind_y: f32,
    wind_z: f32,
    wind_strength: f32,
}

@group(0) @binding(0) var<uniform> p: SimParams;
@group(0) @binding(1) var vel_in: texture_2d<f32>;
@group(0) @binding(2) var scalar_in: texture_2d<f32>;
@group(0) @binding(3) var pres_in: texture_2d<f32>;
@group(0) @binding(4) var aux_in: texture_2d<f32>;
@group(0) @binding(5) var lin_sampler: sampler;
@group(0) @binding(6) var vel_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(7) var scalar_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(8) var pres_out: texture_storage_2d<r32float, write>;

fn sanitize(v: f32, lo: f32, hi: f32) -> f32 {
    // NaN fails `v == v`; clamp keeps fp16 well within finite bounds (INV-FIRE-02).
    return select(0.0, clamp(v, lo, hi), v == v);
}

fn sanitize_vec4(v: vec4f, lo: f32, hi: f32) -> vec4f {
    return vec4f(
        sanitize(v.x, lo, hi),
        sanitize(v.y, lo, hi),
        sanitize(v.z, lo, hi),
        sanitize(v.w, lo, hi),
    );
}

fn safe_pow(x: f32, e: f32) -> f32 {
    return select(0.0, pow(max(x, 1e-6), e), x > 0.0);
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

fn fbm2(q: vec2f) -> f32 {
    return value_noise(q) * 0.65 + value_noise(q * 2.07 + vec2f(13.7, 7.1)) * 0.35;
}

fn in_bounds(gid: vec3<u32>) -> bool {
    return gid.x < p.width && gid.y < p.height;
}

fn cell_uv(gid: vec2<u32>) -> vec2f {
    return (vec2f(gid) + 0.5) / vec2f(f32(p.width), f32(p.height));
}

fn clamp_coord(c: vec2<i32>) -> vec2<i32> {
    return vec2<i32>(
        clamp(c.x, 0, i32(p.width) - 1),
        clamp(c.y, 0, i32(p.height) - 1),
    );
}

// -----------------------------------------------------------------------------
// Pass 0: Clear all simulation fields on reset / generation change
// -----------------------------------------------------------------------------
@compute @workgroup_size(8, 8, 1)
fn clear_fields(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!in_bounds(gid)) {
        return;
    }
    let coord = vec2<i32>(gid.xy);
    textureStore(vel_out, coord, vec4f(0.0));
    textureStore(scalar_out, coord, vec4f(0.0));
    textureStore(pres_out, coord, vec4f(0.0));
}

// -----------------------------------------------------------------------------
// Pass 1: Emit Fuel/Heat + Combustion + Implicit Stefan-Boltzmann T^4 Cooling +
//         Thermal Buoyancy + Curl-Noise Micro-Turbulence
// Reads: vel_in, scalar_in
// Writes: vel_out, scalar_out
// -----------------------------------------------------------------------------
@compute @workgroup_size(8, 8, 1)
fn emit_and_forces(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!in_bounds(gid)) {
        return;
    }
    let coord = vec2<i32>(gid.xy);
    let uv = cell_uv(gid.xy);
    let aspect = f32(p.width) / max(f32(p.height), 1.0);

    let v_raw = textureLoad(vel_in, coord, 0);
    let s_raw = textureLoad(scalar_in, coord, 0);

    var vel = v_raw.xy;
    var temp = max(s_raw.x, 0.0);
    var fuel = max(s_raw.y, 0.0);
    var soot = max(s_raw.z, 0.0);

    let dt = clamp(p.dt, 0.001, 0.033);
    let t = p.time;
    let inten = clamp(p.intensity, 0.0, 1.0);

    // 1. Positivity-preserving implicit Stefan-Boltzmann radiative cooling (INV-FIRE-02):
    //    Solves dT/dt = -k * T^4 analytically over dt => T_next = T / (1 + 3*dt*k*T^3)^(1/3).
    //    Never produces negative T or fp16 NaN, and carves razor-crisp edges!
    let cool_scale = p.cooling_k * (1.0 + 0.55 * smoothstep(0.55, 0.96, uv.y));
    let denom = 1.0 + 3.0 * dt * cool_scale * temp * temp * temp;
    temp = temp / safe_pow(denom, 1.0 / 3.0);
    // Gentle linear ambient dissipation near cold tail so zero-energy cells cleanly reach 0.
    temp = max(0.0, temp - dt * 0.22 * (1.0 - smoothstep(0.0, 0.32, temp)));

    // Fuel burns into heat and decays exponentially.
    let burned = fuel * clamp(p.fuel_burn * dt, 0.0, 0.92);
    fuel = max(0.0, fuel - burned);
    // Combustion raises temperature sharply where fresh fuel reacts.
    temp = max(temp, fuel * 1.18);
    temp = min(temp + burned * 0.72, 1.45);
    // Soot trails slightly above cooling flames and dissipates cleanly.
    soot = clamp(soot * exp(-dt * 2.4) + burned * 0.20, 0.0, 1.0);

    // 2. Mode-specific live emitters.
    if (p.mode == 0u) {
        // Hearth fire (Usage card): jagged dancing multi-tongue burner bed along bottom floor.
        if (inten > 0.005) {
            let bed_y = 0.045;
            let dy = (uv.y - bed_y) / 0.055;
            if (dy > -1.4 && dy < 2.2) {
                let x_span = mix(0.24, 0.42, safe_pow(inten, 0.55));
                // Gently counter-offset burner bed against crosswind so drifting tongues stay framed.
                let bed_x = clamp(0.5 - p.wind_x * 0.11, 0.34, 0.66);
                let dx = (uv.x - bed_x) / max(x_span, 0.08);
                let bed_env = exp(-dx * dx * 1.65) * exp(-dy * dy * 1.60);

                // Smooth, natural rolling ignition tongues along the hearth bed (realistic wood/hearth pace).
                let n1 = fbm2(vec2f(uv.x * 14.0 + sin(t * 1.4) * 0.65, t * 4.2 + uv.y * 3.5));
                let n2 = fbm2(vec2f(uv.x * 26.0 - t * 2.6, t * 6.8 + 5.7));
                let pulse = smoothstep(0.24, 0.86, n1 * 0.58 + n2 * 0.42);

                let emit_fuel = bed_env * (0.30 + 0.88 * pulse) * mix(0.48, 1.16, inten);
                let emit_temp = bed_env * (0.48 + 0.72 * pulse) * mix(0.64, 1.24, inten);
                fuel = max(fuel, emit_fuel);
                temp = max(temp, emit_temp);

                // Controlled upward jet + gentle lateral sway forms organic curling flame tongues inside the card.
                let grid_scale = f32(p.height) / 112.0;
                let flutter = (fbm2(vec2f(uv.x * 11.0 + 3.1, t * 5.2)) - 0.5) * 78.0 * grid_scale;
                let up_kick = (34.0 + 58.0 * inten) * grid_scale * bed_env * (0.45 + 0.85 * pulse);
                vel.x = vel.x + flutter * bed_env * dt * 5.8;
                vel.y = vel.y + up_kick * dt * 5.6;
            }
        }
    } else {
        // Flamethrower (Burnination splash): focused high-velocity turbulent dragon blast!
        if (inten > 0.005) {
            let dp = vec2f((uv.x - p.emitter_x) * aspect, uv.y - p.emitter_y);
            let dir = normalize(vec2f(p.dir_x, p.dir_y));
            let perp_dir = vec2f(-dir.y, dir.x);
            let axial = dot(dp, dir);
            let perp = dot(dp, perp_dir);

            let noz_len = max(p.jet_radius * 3.0, 0.03);
            let noz_rad = max(p.jet_radius, 0.015);
            if (axial > -noz_rad * 0.5 && axial < noz_len * 2.1 && abs(perp) < noz_rad * 2.5) {
                let ax_n = clamp(axial / noz_len, -0.5, 2.0);
                let spread = noz_rad * (0.68 + 0.52 * max(ax_n, 0.0));
                let r2 = (perp * perp) / max(spread * spread, 1e-5);
                let ax_env = smoothstep(-0.35, 0.08, ax_n) * (1.0 - smoothstep(0.60, 1.70, ax_n));
                let nozzle = exp(-r2 * 1.55) * ax_env;

                let turb = fbm2(vec2f(axial * 18.0 - t * 16.0, perp * 22.0 + t * 5.0));
                let burst = 0.65 + 0.58 * turb + p.shockwave * 0.35;
                let emit_f = nozzle * inten * burst * 1.15;
                let emit_t = nozzle * inten * burst * 1.32;

                fuel = max(fuel, emit_f);
                temp = max(temp, emit_t);

                let swirl = (fbm2(vec2f(uv.x * 20.0 - t * 13.0, uv.y * 20.0 + t * 8.0)) - 0.5) * 125.0;
                let target_v = dir * (p.jet_speed * inten * (0.85 + 0.35 * turb)) + perp_dir * swirl;
                let blend = clamp(nozzle * 0.84, 0.0, 0.94);
                vel = mix(vel, target_v, blend);
            }
        }
    }

    // 3. Thermal buoyancy (+y is UP!): hot pockets accelerate upward!
    let buoy_force = p.buoyancy * temp - 0.12 * soot;
    vel.y = vel.y + buoy_force * dt;

    // 3b. Gentle 3D ambient breeze (hearth mode): slow undulating directional wind with boundary-layer
    //     height shear so coals stay grounded while upper flame tongues lean naturally in 3D.
    if (p.mode == 0u && p.wind_strength > 0.001) {
        let grid_scale = f32(p.height) / 112.0;
        let gust_field = fbm2(vec2f(uv.x * 2.6 - t * 0.55 * p.wind_x, uv.y * 2.2 - t * 0.45));
        let slow_wave = 0.78 + 0.22 * sin(t * 0.95 + uv.y * 1.8) + 0.24 * (gust_field - 0.5);
        let height_shear = smoothstep(0.03, 0.42, uv.y);
        let wind_profile = (0.28 + 0.96 * height_shear) * slow_wave * grid_scale;

        // Horizontal crosswind (+x right, -x left) and vertical pitch draft (+y updraft, -y downdraft).
        vel.x = vel.x + p.wind_x * 74.0 * wind_profile * dt;
        vel.y = vel.y + p.wind_y * 48.0 * wind_profile * dt;

        // 3D depth breeze (+z toward viewer fans flames outward & stokes face; -z away narrows & tucks back).
        let center_offset = uv.x - clamp(0.5 - p.wind_x * 0.08, 0.36, 0.64);
        vel.x = vel.x + center_offset * p.wind_z * 38.0 * height_shear * slow_wave * grid_scale * dt;
        // Slight buoyancy shift with depth lean so forward-blown fire billows broader while receding fire stretches back.
        vel.y = vel.y - max(p.wind_z, 0.0) * 16.0 * height_shear * grid_scale * dt + max(-p.wind_z, 0.0) * 12.0 * height_shear * grid_scale * dt;
        if (p.wind_z > 0.05 && temp > 0.16) {
            let oxy = p.wind_z * 0.11 * smoothstep(0.16, 0.55, temp) * height_shear * dt;
            temp = min(temp + oxy, 1.44);
        }
    }

    // 4. Subtle divergence-free curl-noise micro-turbulence inside hot gas keeps tongues lively.
    if (temp > 0.06 && p.curl_noise > 0.001) {
        let curl_rate = select(2.8, 1.9, p.mode == 0u);
        let np = vec2f(uv.x * aspect * 7.5, uv.y * 7.5 - t * curl_rate);
        let eps_n = 0.04;
        let nx1 = fbm2(np + vec2f(0.0, eps_n));
        let nx0 = fbm2(np - vec2f(0.0, eps_n));
        let ny1 = fbm2(np + vec2f(eps_n, 0.0));
        let ny0 = fbm2(np - vec2f(eps_n, 0.0));
        let curl_v = vec2f((nx1 - nx0) / (2.0 * eps_n), -(ny1 - ny0) / (2.0 * eps_n));
        vel = vel + curl_v * (p.curl_noise * smoothstep(0.06, 0.55, temp) * dt);
    }

    // 5. Interactive "invisible stick" swept capsule parting, momentum wake, and twin-vortex shear.
    //    Runs solely in Pass 1 so curl -> vorticity confinement -> Jacobi pressure projection keeps
    //    flow incompressible and rolls organic eddies with zero phantom ignition in cold air (INV-STICK-04).
    if (p.stick_active > 0.001) {
        let a = vec2f(p.prev_stick_x * aspect, p.prev_stick_y);
        let b = vec2f(p.stick_x * aspect, p.stick_y);
        let q = vec2f(uv.x * aspect, uv.y);
        let ab = b - a;
        let ab_len2 = dot(ab, ab);
        let h = select(0.0, clamp(dot(q - a, ab) / max(ab_len2, 1e-8), 0.0, 1.0), ab_len2 > 1e-8);
        let diff = q - (a + ab * h);
        let dist = length(diff);
        let r_eff = clamp(p.stick_radius, 0.015, 0.18);

        if (dist < r_eff * 2.6) {
            let act = clamp(p.stick_active, 0.0, 1.0);
            let n_hat = select(vec2f(1.0, 0.0), diff / max(dist, 1e-5), dist > 1e-5);
            let v_stick = vec2f(p.stick_vx, p.stick_vy);
            let stick_spd = length(v_stick);
            let move_w = smoothstep(12.0, 90.0, stick_spd);
            let move_dir = select(vec2f(0.0, 1.0), v_stick / max(stick_spd, 1e-4), stick_spd > 1e-4);
            let move_perp = vec2f(-move_dir.y, move_dir.x);

            let core = 1.0 - smoothstep(0.0, r_eff, dist);
            let shell = exp(-(dist * dist) / max(r_eff * r_eff * 0.95, 1e-6));
            let d_norm = dist / r_eff;
            let shear_ring = smoothstep(0.35, 1.05, d_norm) * (1.0 - smoothstep(1.25, 2.50, d_norm));

            // 5a. Bluff-body flow parting: redirect incoming flame tangentially around both flanks of the stick.
            let v_rel = vel - v_stick;
            let vn = dot(v_rel, n_hat);
            if (vn < 0.0) {
                let deflect_w = shell * act * 0.88;
                vel = vel - n_hat * (vn * deflect_w);
                let t_raw = v_rel - n_hat * vn;
                let t_len = length(t_raw);
                let perp_n = vec2f(-n_hat.y, n_hat.x);
                let tie = select(diff.y, diff.x, abs(n_hat.y) >= abs(n_hat.x));
                let split_side = select(-1.0, 1.0, tie >= 0.0);
                let t_hat = select(perp_n * split_side, t_raw / max(t_len, 1e-4), t_len > 2.0);
                vel = vel + t_hat * ((-vn) * 0.72 * deflect_w);
            }
            let part_push = (32.0 + 0.16 * length(vel)) * core * (1.0 - 0.5 * move_w) * act;
            vel = vel + n_hat * (part_push * dt * 10.0);

            // 5b. Moving wake: viscous drag along sweep vector + opposing twin-vortex shear on the flanks.
            let wake_blend = clamp(shell * (0.28 + 0.54 * move_w) * act, 0.0, 0.80);
            vel = mix(vel, v_stick * 0.92, wake_blend * move_w);

            let lat = dot(diff, move_perp) / max(r_eff, 1e-4);
            let lat_sign = select(-1.0, 1.0, lat >= 0.0);
            let shear_mag = min(stick_spd, 340.0) * 0.52 * move_w * shear_ring * act;
            let vortex_dir = normalize(-move_dir * 0.65 + move_perp * (lat_sign * 0.75));
            vel = vel + vortex_dir * (shear_mag * dt * 14.0);

            // 5c. Core thermal parting (carves clean dark cleft when held still, fades when dragging)
            //     + subtle oxygen-fanning glow strictly on existing hot gas (zero soot, zero phantom ignition).
            let core_cool = core * (1.0 - 0.55 * move_w) * act;
            temp = temp * (1.0 - 0.48 * core_cool);
            fuel = fuel * (1.0 - 0.62 * core_cool);

            let whip = smoothstep(130.0, 350.0, stick_spd) * shear_ring * act;
            if (whip > 0.01 && temp > 0.14) {
                temp = min(temp + whip * smoothstep(0.14, 0.55, temp) * 0.22, 1.40);
            }
        }
    }

    // 5d. Interactive mouse-click / hold-drag "blowing on the flames" air jet!
    //     Creates a realistic outward breath cone + directional drag gust + counter-rotating
    //     billows + oxygen-fanning ember flare on existing hot gas (zero phantom ignition).
    if (p.blow_strength > 0.001) {
        let a = vec2f(p.prev_stick_x * aspect, p.prev_stick_y);
        let b = vec2f(p.stick_x * aspect, p.stick_y);
        let q = vec2f(uv.x * aspect, uv.y);
        let ab = b - a;
        let ab_len2 = dot(ab, ab);
        let h = select(0.0, clamp(dot(q - a, ab) / max(ab_len2, 1e-8), 0.0, 1.0), ab_len2 > 1e-8);
        let diff = q - (a + ab * h);
        let b_dist = length(diff);
        let r_blow = clamp(p.blow_radius, 0.05, 0.30);

        if (b_dist < r_blow * 2.8) {
            let blow = clamp(p.blow_strength, 0.0, 1.0);
            let b_norm = b_dist / r_blow;
            let n_hat = select(vec2f(1.0, 0.0), diff / max(b_dist, 1e-5), b_dist > 1e-5);
            let v_drag = vec2f(p.stick_vx, p.stick_vy);
            let drag_spd = length(v_drag);
            let drag_w = smoothstep(8.0, 110.0, drag_spd);
            let drag_dir = select(vec2f(0.0, 1.0), v_drag / max(drag_spd, 1e-4), drag_spd > 1e-4);
            let drag_perp = vec2f(-drag_dir.y, drag_dir.x);

            // Living breath turbulence so holding the click feels like a continuous real gust.
            let gust_noise = 0.78 + 0.42 * fbm2(vec2f(uv.x * 18.0 + t * 5.0, uv.y * 16.0 - t * 6.5));
            let cone = exp(-(b_norm * b_norm) * 0.92);
            let core_blow = 1.0 - smoothstep(0.0, 0.78, b_norm);
            let stoke_ring = smoothstep(0.42, 1.05, b_norm) * (1.0 - smoothstep(1.15, 2.40, b_norm));

            // Outward radial blast + gentle downward/lateral flattening bends tongues away from breath!
            let spread_dir = normalize(vec2f(n_hat.x * 1.25, n_hat.y * 0.85 - 0.32));
            let radial_impulse = (155.0 + 0.30 * length(vel)) * cone * blow * gust_noise;
            vel = vel + spread_dir * (radial_impulse * dt * 11.0);

            // Real-time drag wind: sweeping while holding whips the flame plume in the drag direction.
            if (drag_w > 0.01) {
                let drag_push = clamp(cone * (0.45 + 0.45 * drag_w) * blow, 0.0, 0.85);
                vel = mix(vel, v_drag * 1.05, drag_push * drag_w);
                let side = select(-1.0, 1.0, dot(diff, drag_perp) >= 0.0);
                let billow_dir = normalize(drag_dir * 0.45 + drag_perp * (side * 0.88));
                vel = vel + billow_dir * (min(drag_spd, 360.0) * 0.55 * stoke_ring * blow * dt * 12.0);
            } else {
                // Stationary blow spins twin outward rolling curls along both sides of the crater.
                let swirl_side = select(-1.0, 1.0, diff.x >= 0.0);
                let curl_dir = vec2f(swirl_side * 0.82, 0.57);
                vel = vel + curl_dir * (115.0 * stoke_ring * blow * gust_noise * dt * 10.0);
            }

            // Center breath dip pushes hot flame out of the direct air-jet impact point...
            let dip = core_blow * blow * (1.0 - 0.35 * drag_w);
            temp = temp * (1.0 - 0.56 * dip);
            fuel = fuel * (1.0 - 0.62 * dip);

            // ...while oxygen mixing along the outer collar stokes existing flames hotter & brighter!
            if (temp > 0.12) {
                let oxygen_stoke = stoke_ring * blow * gust_noise * smoothstep(0.12, 0.48, temp);
                temp = min(temp + oxygen_stoke * 0.36, 1.45);
            }
        }
    }

    // Gentle velocity damping & clamping to prevent CFL blowup (safe in fp16).
    vel = vel * p.vel_damping;
    let speed = length(vel);
    if (speed > 480.0) {
        vel = vel * (480.0 / speed);
    }

    // Open-top / side damping band prevents boundary reflections.
    if (gid.x == 0u || gid.x == p.width - 1u) {
        vel.x = vel.x * 0.2;
    }
    if (gid.y == 0u) {
        vel.y = max(vel.y, 0.0);
    }

    textureStore(vel_out, coord, sanitize_vec4(vec4f(vel, v_raw.z, v_raw.w), -480.0, 480.0));
    textureStore(scalar_out, coord, sanitize_vec4(vec4f(temp, fuel, soot, 0.0), 0.0, 2.5));
}

// -----------------------------------------------------------------------------
// Pass 2: Compute 2D Scalar Vorticity (curl ω = ∂v/∂x - ∂u/∂y) -> stored in vel.z
// -----------------------------------------------------------------------------
@compute @workgroup_size(8, 8, 1)
fn compute_curl(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!in_bounds(gid)) {
        return;
    }
    let c = vec2<i32>(gid.xy);
    let v_c = textureLoad(vel_in, c, 0);
    let v_l = textureLoad(vel_in, clamp_coord(c + vec2<i32>(-1, 0)), 0).y;
    let v_r = textureLoad(vel_in, clamp_coord(c + vec2<i32>(1, 0)), 0).y;
    let u_b = textureLoad(vel_in, clamp_coord(c + vec2<i32>(0, -1)), 0).x;
    let u_t = textureLoad(vel_in, clamp_coord(c + vec2<i32>(0, 1)), 0).x;
    let curl = 0.5 * ((v_r - v_l) - (u_t - u_b));
    textureStore(vel_out, c, sanitize_vec4(vec4f(v_c.x, v_c.y, curl, v_c.w), -480.0, 480.0));
}

// -----------------------------------------------------------------------------
// Pass 3: Vorticity Confinement — amplifies rolling Kelvin-Helmholtz eddies!
// -----------------------------------------------------------------------------
@compute @workgroup_size(8, 8, 1)
fn vorticity_confinement(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!in_bounds(gid)) {
        return;
    }
    let c = vec2<i32>(gid.xy);
    let v_c = textureLoad(vel_in, c, 0);
    var vel = v_c.xy;

    if (gid.x > 0u && gid.x < p.width - 1u && gid.y > 0u && gid.y < p.height - 1u) {
        let w_l = abs(textureLoad(vel_in, c + vec2<i32>(-1, 0), 0).z);
        let w_r = abs(textureLoad(vel_in, c + vec2<i32>(1, 0), 0).z);
        let w_b = abs(textureLoad(vel_in, c + vec2<i32>(0, -1), 0).z);
        let w_t = abs(textureLoad(vel_in, c + vec2<i32>(0, 1), 0).z);
        let w_c = v_c.z;

        let grad = 0.5 * vec2f(w_r - w_l, w_t - w_b);
        let n = grad / (length(grad) + 1e-4);
        // N × (0, 0, ω) = (N.y * ω, -N.x * ω) reinforces vortex rotation.
        let f_conf = p.vorticity_eps * vec2f(n.y * w_c, -n.x * w_c);
        vel = vel + f_conf * clamp(p.dt, 0.001, 0.033);
    }

    let spd = length(vel);
    if (spd > 480.0) {
        vel = vel * (480.0 / spd);
    }
    textureStore(vel_out, c, sanitize_vec4(vec4f(vel, v_c.z, v_c.w), -480.0, 480.0));
}

// -----------------------------------------------------------------------------
// Pass 4: Semi-Lagrangian Velocity Self-Advection
// -----------------------------------------------------------------------------
@compute @workgroup_size(8, 8, 1)
fn advect_velocity(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!in_bounds(gid)) {
        return;
    }
    let c = vec2<i32>(gid.xy);
    let size = vec2f(f32(p.width), f32(p.height));
    let uv = cell_uv(gid.xy);
    let v_here = textureLoad(vel_in, c, 0);

    // Midpoint RK2 backtrace preserves curved vortex trajectories better than Euler!
    let dt = clamp(p.dt, 0.001, 0.033);
    let mid_uv = clamp(uv - 0.5 * dt * v_here.xy / size, vec2f(0.5) / size, vec2f(1.0) - vec2f(0.5) / size);
    let v_mid = textureSampleLevel(vel_in, lin_sampler, mid_uv, 0.0).xy;
    let back_uv = clamp(uv - dt * v_mid / size, vec2f(0.5) / size, vec2f(1.0) - vec2f(0.5) / size);
    let adv = textureSampleLevel(vel_in, lin_sampler, back_uv, 0.0).xy;

    textureStore(vel_out, c, sanitize_vec4(vec4f(adv, v_here.z, v_here.w), -480.0, 480.0));
}

// -----------------------------------------------------------------------------
// Pass 5: Velocity Divergence (∇·u) -> stored in vel.w
// -----------------------------------------------------------------------------
@compute @workgroup_size(8, 8, 1)
fn compute_divergence(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!in_bounds(gid)) {
        return;
    }
    let c = vec2<i32>(gid.xy);
    let v_c = textureLoad(vel_in, c, 0);
    let u_l = textureLoad(vel_in, clamp_coord(c + vec2<i32>(-1, 0)), 0).x;
    let u_r = textureLoad(vel_in, clamp_coord(c + vec2<i32>(1, 0)), 0).x;
    let v_b = textureLoad(vel_in, clamp_coord(c + vec2<i32>(0, -1)), 0).y;
    let v_t = textureLoad(vel_in, clamp_coord(c + vec2<i32>(0, 1)), 0).y;
    let div = 0.5 * ((u_r - u_l) + (v_t - v_b));
    textureStore(vel_out, c, sanitize_vec4(vec4f(v_c.x, v_c.y, v_c.z, div), -480.0, 480.0));
}

// -----------------------------------------------------------------------------
// Pass 6: Jacobi Pressure Solver (R32Float, textureLoad only — INV-FIRE-01)
// -----------------------------------------------------------------------------
@compute @workgroup_size(8, 8, 1)
fn jacobi_pressure(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!in_bounds(gid)) {
        return;
    }
    let c = vec2<i32>(gid.xy);

    // Open-top outlet (p = 0 at top row) lets fire rise & vent naturally without ceiling splatter!
    if (gid.y == p.height - 1u) {
        textureStore(pres_out, c, vec4f(0.0));
        return;
    }
    // In flamethrower mode, left edge is also an open outlet.
    if (p.mode == 1u && gid.x == 0u) {
        textureStore(pres_out, c, vec4f(0.0));
        return;
    }

    let p_l = textureLoad(pres_in, clamp_coord(c + vec2<i32>(-1, 0)), 0).x;
    let p_r = textureLoad(pres_in, clamp_coord(c + vec2<i32>(1, 0)), 0).x;
    let p_b = textureLoad(pres_in, clamp_coord(c + vec2<i32>(0, -1)), 0).x;
    let p_t = textureLoad(pres_in, clamp_coord(c + vec2<i32>(0, 1)), 0).x;
    let div = textureLoad(vel_in, c, 0).w;

    let p_next = (p_l + p_r + p_b + p_t - div) * 0.25;
    textureStore(pres_out, c, vec4f(sanitize(p_next, -8000.0, 8000.0), 0.0, 0.0, 0.0));
}

// -----------------------------------------------------------------------------
// Pass 7: Subtract Pressure Gradient -> divergence-free incompressible velocity
// -----------------------------------------------------------------------------
@compute @workgroup_size(8, 8, 1)
fn project_velocity(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!in_bounds(gid)) {
        return;
    }
    let c = vec2<i32>(gid.xy);
    let v_c = textureLoad(vel_in, c, 0);
    let p_l = textureLoad(pres_in, clamp_coord(c + vec2<i32>(-1, 0)), 0).x;
    let p_r = textureLoad(pres_in, clamp_coord(c + vec2<i32>(1, 0)), 0).x;
    let p_b = textureLoad(pres_in, clamp_coord(c + vec2<i32>(0, -1)), 0).x;
    let p_t = textureLoad(pres_in, clamp_coord(c + vec2<i32>(0, 1)), 0).x;

    var vel = v_c.xy - 0.5 * vec2f(p_r - p_l, p_t - p_b);
    if (gid.y == 0u) {
        vel.y = max(vel.y, 0.0);
    }
    let spd = length(vel);
    if (spd > 480.0) {
        vel = vel * (480.0 / spd);
    }
    textureStore(vel_out, c, sanitize_vec4(vec4f(vel, v_c.z, v_c.w), -480.0, 480.0));
}

// -----------------------------------------------------------------------------
// Pass 8a: MacCormack Scalar Advection — Step 1 (Forward Predictor -> scalar_out)
// -----------------------------------------------------------------------------
@compute @workgroup_size(8, 8, 1)
fn advect_scalar_fwd(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!in_bounds(gid)) {
        return;
    }
    let c = vec2<i32>(gid.xy);
    let size = vec2f(f32(p.width), f32(p.height));
    let uv = cell_uv(gid.xy);
    let v_here = textureLoad(vel_in, c, 0).xy;
    let dt = clamp(p.dt, 0.001, 0.033);

    let back_uv = uv - dt * v_here / size;
    // Out-of-bounds ambient air is strictly cold (0.0) so flames don't smear along edges.
    if (back_uv.x < 0.0 || back_uv.x > 1.0 || back_uv.y < 0.0 || back_uv.y > 1.0) {
        textureStore(scalar_out, c, vec4f(0.0));
        return;
    }
    let phi_hat = textureSampleLevel(scalar_in, lin_sampler, back_uv, 0.0);
    textureStore(scalar_out, c, sanitize_vec4(phi_hat, 0.0, 2.5));
}

// -----------------------------------------------------------------------------
// Pass 8b: MacCormack Scalar Advection — Step 2 (Error Correction + Min/Max Clamp)
// Reads: scalar_in = phi_n (original), aux_in = phi_hat (predictor from 8a)
// Writes: scalar_out = phi_{n+1} (sharp, crisp, unconditionally stable!)
// -----------------------------------------------------------------------------
@compute @workgroup_size(8, 8, 1)
fn advect_scalar_maccormack(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (!in_bounds(gid)) {
        return;
    }
    let c = vec2<i32>(gid.xy);
    let size = vec2f(f32(p.width), f32(p.height));
    let uv = cell_uv(gid.xy);
    let v_here = textureLoad(vel_in, c, 0).xy;
    let dt = clamp(p.dt, 0.001, 0.033);

    let back_pos = vec2f(gid.xy) - dt * v_here;
    let back_uv = (back_pos + 0.5) / size;
    if (back_uv.x < 0.0 || back_uv.x > 1.0 || back_uv.y < 0.0 || back_uv.y > 1.0) {
        textureStore(scalar_out, c, vec4f(0.0));
        return;
    }

    let phi_orig = textureLoad(scalar_in, c, 0);
    let phi_hat = textureLoad(aux_in, c, 0);

    // Reverse trace from predictor to estimate truncation error.
    let fwd_uv = clamp(uv + dt * v_here / size, vec2f(0.5) / size, vec2f(1.0) - vec2f(0.5) / size);
    let phi_back = textureSampleLevel(aux_in, lin_sampler, fwd_uv, 0.0);

    let corrected = phi_hat + 0.5 * (phi_orig - phi_back);

    // Monotonicity limiter: clamp corrected value to the 2x2 neighborhood around back_pos.
    let base = vec2<i32>(floor(back_pos));
    let s00 = textureLoad(scalar_in, clamp_coord(base + vec2<i32>(0, 0)), 0);
    let s10 = textureLoad(scalar_in, clamp_coord(base + vec2<i32>(1, 0)), 0);
    let s01 = textureLoad(scalar_in, clamp_coord(base + vec2<i32>(0, 1)), 0);
    let s11 = textureLoad(scalar_in, clamp_coord(base + vec2<i32>(1, 1)), 0);
    let s_min = min(min(s00, s10), min(s01, s11));
    let s_max = max(max(s00, s10), max(s01, s11));

    let clamped = clamp(corrected, s_min, s_max);
    textureStore(scalar_out, c, sanitize_vec4(clamped, 0.0, 2.5));
}
