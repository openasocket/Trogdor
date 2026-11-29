//! Burninator Ink with discrete heat levels and per-theme fire palettes; unchanged Dock frames are never redrawn.
use std::{io::Cursor, sync::OnceLock};
use trogdor::model::DesktopTheme;

pub fn decode(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
    let mut reader = png::Decoder::new(Cursor::new(bytes))
        .read_info()
        .expect("validated embedded brand PNG");
    let mut out = vec![0; reader.output_buffer_size().expect("bounded brand asset")];
    let info = reader
        .next_frame(&mut out)
        .expect("validated embedded brand pixels");
    out.truncate(info.buffer_size());
    if info.color_type == png::ColorType::Rgb {
        out = out
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect();
    } else {
        assert_eq!(info.color_type, png::ColorType::Rgba);
    }
    (info.width, info.height, out)
}
pub const TAGLINE: &str = "The Token Burninator!";

pub const MARK: &[u8] =
    include_bytes!("../../assets/brand/options/02-burninator-ink/mark-transparent.png");
pub const HERO_SPLASH: &[u8] =
    include_bytes!("../../assets/brand/options/02-burninator-ink/trogdor-splash-rgba.png");
pub fn mark() -> iced::widget::image::Handle {
    let (w, h, pixels) = decode(MARK);
    iced::widget::image::Handle::from_rgba(w, h, pixels)
}
pub fn hero_splash() -> iced::widget::image::Handle {
    static HANDLE: OnceLock<iced::widget::image::Handle> = OnceLock::new();
    HANDLE
        .get_or_init(|| {
            let (w, h, pixels) = decode(HERO_SPLASH);
            iced::widget::image::Handle::from_rgba(w, h, pixels)
        })
        .clone()
}

#[inline]
fn smoothstep(lo: f32, hi: f32, x: f32) -> f32 {
    let t = ((x - lo) / (hi - lo).max(1e-5)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn hash_grad2(ix: i32, iy: i32) -> (f32, f32) {
    let mut n = (ix.wrapping_mul(374_761_393))
        .wrapping_add(iy.wrapping_mul(668_265_263))
        .wrapping_add(1_442_695_041);
    n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
    let bits = (n ^ (n >> 16)) as u32;
    let angle = ((bits & 0x00FF_FFFF) as f32 / 16_777_215.0) * std::f32::consts::TAU;
    (angle.cos(), angle.sin())
}

/// Smooth C2 quintic 2D gradient noise (zero blocky value-noise artifacts).
#[inline]
fn value_noise(x: f32, y: f32) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - x.floor();
    let fy = y - y.floor();
    let ux = fx * fx * fx * (fx * (fx * 6.0 - 15.0) + 10.0);
    let uy = fy * fy * fy * (fy * (fy * 6.0 - 15.0) + 10.0);
    let (g00x, g00y) = hash_grad2(ix, iy);
    let (g10x, g10y) = hash_grad2(ix.wrapping_add(1), iy);
    let (g01x, g01y) = hash_grad2(ix, iy.wrapping_add(1));
    let (g11x, g11y) = hash_grad2(ix.wrapping_add(1), iy.wrapping_add(1));
    let a = g00x * fx + g00y * fy;
    let b = g10x * (fx - 1.0) + g10y * fy;
    let c = g01x * fx + g01y * (fy - 1.0);
    let d = g11x * (fx - 1.0) + g11y * (fy - 1.0);
    let ab = a + (b - a) * ux;
    let cd = c + (d - c) * ux;
    ((ab + (cd - ab) * uy) * 0.5 + 0.5).clamp(0.0, 1.0)
}

/// 4-octave rotated soft-creased turbulence for roaring silky flame curtains in the 128x128 app icon.
fn ridged_fire(mut x: f32, mut y: f32) -> f32 {
    let mut val = 0.0;
    let mut amp = 0.54;
    let mut weight = 1.0;
    for _ in 0..4 {
        let centered = value_noise(x, y) * 2.0 - 1.0;
        let n = (1.0 - (centered * centered + 0.04).sqrt()).clamp(0.0, 1.0);
        let r = n * n * (3.0 - 2.0 * n) * weight;
        weight = (r * 1.4).clamp(0.2, 1.0);
        val += amp * r;
        let nx = (0.80 * x - 0.60 * y) * 2.02 + 7.3;
        let ny = (0.60 * x + 0.80 * y) * 2.02 + 11.7;
        x = nx;
        y = ny;
        amp *= 0.50;
    }
    val.clamp(0.0, 1.2)
}

/// Theme-matched photographic fire ramp in sRGB [0..255] for Dock & tray icon flames.
fn fire_srgb(temp: f32, theme: DesktopTheme) -> [f32; 3] {
    let t = temp.clamp(0.0, 1.0);
    let stops: [(f32, [f32; 3]); 5] = match theme {
        DesktopTheme::Graphite => [
            (0.00, [52.0, 6.0, 3.0]),
            (0.28, [186.0, 26.0, 6.0]),
            (0.56, [246.0, 96.0, 12.0]),
            (0.80, [255.0, 198.0, 48.0]),
            (1.00, [255.0, 250.0, 224.0]),
        ],
        DesktopTheme::Midnight => [
            (0.00, [8.0, 18.0, 64.0]),
            (0.28, [22.0, 82.0, 214.0]),
            (0.56, [48.0, 162.0, 255.0]),
            (0.80, [138.0, 224.0, 255.0]),
            (1.00, [232.0, 248.0, 255.0]),
        ],
        DesktopTheme::Paper => [
            (0.00, [56.0, 10.0, 16.0]),
            (0.28, [148.0, 24.0, 20.0]),
            (0.56, [206.0, 68.0, 24.0]),
            (0.80, [244.0, 156.0, 52.0]),
            (1.00, [255.0, 236.0, 196.0]),
        ],
    };
    for pair in stops.windows(2) {
        let (t0, c0) = pair[0];
        let (t1, c1) = pair[1];
        if t <= t1 {
            let f = smoothstep(t0, t1, t);
            return [
                c0[0] + (c1[0] - c0[0]) * f,
                c0[1] + (c1[1] - c0[1]) * f,
                c0[2] + (c1[2] - c0[2]) * f,
            ];
        }
    }
    stops[4].1
}

/// Downscale the Burninator Ink dragon mark to a square RGBA tray icon with theme-matched burn glow.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn tray_rgba(size: u32, intensity: f32, theme: DesktopTheme) -> Vec<u8> {
    static SOURCE: OnceLock<(u32, u32, Vec<u8>)> = OnceLock::new();
    let (sw, sh, src) = SOURCE.get_or_init(|| decode(MARK));
    let size = size.clamp(1, 512);
    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    let intensity = if intensity.is_finite() {
        intensity.clamp(0., 1.)
    } else {
        0.
    };
    for y in 0..size {
        let y0 = (y as u64 * *sh as u64 / size as u64) as u32;
        let y1 = (((y + 1) as u64 * *sh as u64).div_ceil(size as u64) as u32)
            .max(y0 + 1)
            .min(*sh);
        let h = 1.0 - y as f32 / (size.max(2) - 1) as f32;
        for x in 0..size {
            let x0 = (x as u64 * *sw as u64 / size as u64) as u32;
            let x1 = (((x + 1) as u64 * *sw as u64).div_ceil(size as u64) as u32)
                .max(x0 + 1)
                .min(*sw);
            let mut sum = [0u64; 4];
            let mut count = 0u64;
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let idx = ((sy * *sw + sx) * 4) as usize;
                    let a = src[idx + 3] as u64;
                    for c in 0..3 {
                        sum[c] += src[idx + c] as u64 * a;
                    }
                    sum[3] += a;
                    count += 1;
                }
            }
            let dst = ((y * size + x) * 4) as usize;
            let alpha = (sum[3] / count.max(1)) as u8;
            let u = x as f32 / (size.max(2) - 1) as f32;
            let mut halo_rgba = [0.0f32; 4];
            if alpha < 255 && intensity > 0.30 {
                let dx = (u - 0.50) * 2.0;
                let dy = (h - 0.45) * 2.0;
                let radial = (1.0 - (dx * dx + dy * dy * 0.85)).max(0.0);
                let turb = ridged_fire(u * 5.2, h * 4.8);
                let aura = smoothstep(0.18, 0.82, radial * (0.55 + 0.75 * turb))
                    * smoothstep(0.30, 1.0, intensity);
                if aura > 0.08 {
                    let col = fire_srgb((0.35 + aura * 0.58) * intensity, theme);
                    halo_rgba = [
                        col[0].clamp(0.0, 255.0),
                        col[1].clamp(0.0, 255.0),
                        col[2].clamp(0.0, 255.0),
                        (aura * 225.0).clamp(0.0, 255.0),
                    ];
                }
            }
            if alpha == 0 {
                out[dst] = halo_rgba[0] as u8;
                out[dst + 1] = halo_rgba[1] as u8;
                out[dst + 2] = halo_rgba[2] as u8;
                out[dst + 3] = halo_rgba[3] as u8;
                continue;
            }
            let mut rgb = [
                sum[0].checked_div(sum[3]).unwrap_or(0) as f32,
                sum[1].checked_div(sum[3]).unwrap_or(0) as f32,
                sum[2].checked_div(sum[3]).unwrap_or(0) as f32,
            ];
            // Supercharge Trogdor's breath flames to match the active theme fire palette.
            if intensity > 0. && rgb[0] > rgb[1] * 1.1 {
                let mix = intensity * 0.65;
                let hot = fire_srgb(0.84, theme);
                for c in 0..3 {
                    rgb[c] = rgb[c] * (1. - mix) + hot[c] * mix;
                }
            }
            // Composite semi-transparent dragon edge pixels over the fire aura (src_over) for zero dark seam.
            if alpha < 255 && halo_rgba[3] > 0.5 {
                let fa = alpha as f32 / 255.0;
                let ba = halo_rgba[3] / 255.0;
                let out_a = fa + ba * (1.0 - fa);
                if out_a > 1e-4 {
                    for c in 0..3 {
                        rgb[c] = (rgb[c] * fa + halo_rgba[c] * ba * (1.0 - fa)) / out_a;
                    }
                    out[dst] = rgb[0].clamp(0.0, 255.0) as u8;
                    out[dst + 1] = rgb[1].clamp(0.0, 255.0) as u8;
                    out[dst + 2] = rgb[2].clamp(0.0, 255.0) as u8;
                    out[dst + 3] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
                    continue;
                }
            }
            out[dst] = rgb[0].clamp(0.0, 255.0) as u8;
            out[dst + 1] = rgb[1].clamp(0.0, 255.0) as u8;
            out[dst + 2] = rgb[2].clamp(0.0, 255.0) as u8;
            out[dst + 3] = alpha;
        }
    }
    out
}
/// Convert the square tray icon to big-endian ARGB32 bytes for KDE/Ubuntu StatusNotifierItem.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn tray_argb32(size: u32, intensity: f32, theme: DesktopTheme) -> Vec<u8> {
    let rgba = tray_rgba(size, intensity, theme);
    let mut argb = Vec::with_capacity(rgba.len());
    for px in rgba.as_chunks::<4>().0 {
        argb.extend_from_slice(&[px[3], px[0], px[1], px[2]]);
    }
    argb
}

struct BaseIcon {
    rgba: Vec<u8>,
    /// 0 = dark squircle background, 1 = dragon body / outline, 2 = breath flame
    kind: Vec<u8>,
    /// 0.0..=1.0 rim proximity along Trogdor's silhouette for fire backlighting
    rim: Vec<f32>,
}

fn base_icon() -> &'static BaseIcon {
    static BASE: OnceLock<BaseIcon> = OnceLock::new();
    BASE.get_or_init(|| {
        let (w, h, source) = decode(include_bytes!(
            "../../assets/brand/options/02-burninator-ink/icon-1024.png"
        ));
        assert_eq!((w, h), (1024, 1024));
        let mut rgba = vec![0u8; 128 * 128 * 4];
        for y in 0..128 {
            for x in 0..128 {
                let mut sum = [0u32; 4];
                for dy in 0..8 {
                    for dx in 0..8 {
                        let i = ((y * 8 + dy) * 1024 + x * 8 + dx) * 4;
                        let a = source[i + 3] as u32;
                        for c in 0..3 {
                            sum[c] += source[i + c] as u32 * a;
                        }
                        sum[3] += a;
                    }
                }
                let i = (y * 128 + x) * 4;
                for c in 0..3 {
                    rgba[i + c] = sum[c].checked_div(sum[3]).unwrap_or(0) as u8;
                }
                rgba[i + 3] = (sum[3] / 64) as u8;
            }
        }
        // Classify dragon core pixels (green scales, white teeth/eye, breath flame) vs squircle bg.
        let mut core = vec![0u8; 128 * 128];
        for y in 0..128 {
            for x in 0..128 {
                let idx = y * 128 + x;
                let i = idx * 4;
                if rgba[i + 3] < 16 {
                    continue;
                }
                let (r, g, b) = (rgba[i] as f32, rgba[i + 1] as f32, rgba[i + 2] as f32);
                let is_green = g > r * 1.10 && g > 55.0;
                // Include anti-aliased eye/teeth pixels inside Trogdor's head region so his eye stays crisp.
                let in_head_feature = (46..=60).contains(&x) && (27..=44).contains(&y);
                let is_white = (r > 175.0 && g > 175.0 && b > 175.0)
                    || (in_head_feature && r > 70.0 && g > 70.0 && b > 70.0);
                let is_breath = r > 125.0 && r > b * 1.55 && x < 54 && y > 18 && y < 60;
                if is_breath {
                    core[idx] = 2;
                } else if is_green || is_white {
                    core[idx] = 1;
                }
            }
        }
        // Include Trogdor's dark comic ink outline immediately bordering his body & breath.
        let mut kind = core.clone();
        for y in 2..126 {
            for x in 2..126 {
                let idx = y * 128 + x;
                if core[idx] != 0 {
                    continue;
                }
                let i = idx * 4;
                let dark_ink =
                    rgba[i + 3] > 200 && rgba[i] < 24 && rgba[i + 1] < 22 && rgba[i + 2] < 20;
                if !dark_ink {
                    continue;
                }
                'search: for dy in -2i32..=2 {
                    for dx in -2i32..=2 {
                        let n = ((y as i32 + dy) * 128 + (x as i32 + dx)) as usize;
                        if core[n] != 0 {
                            kind[idx] = 1;
                            break 'search;
                        }
                    }
                }
            }
        }
        // Compute silhouette edge proximity strictly on Trogdor's green scales (preserving crisp
        // dark comic ink outlines and his white eye/teeth without orange bleed).
        // Bounds `4..124` guarantee `(y + dy)` and `(x + dx)` stay within `0..128` for `dy/dx in -4..=4`.
        let mut rim = vec![0.0f32; 128 * 128];
        for y in 4..124 {
            for x in 4..124 {
                let idx = y * 128 + x;
                let i = idx * 4;
                let (r, g) = (rgba[i] as f32, rgba[i + 1] as f32);
                if core[idx] != 1 || g <= r * 1.10 {
                    continue;
                }
                let mut min_dist = 99.0f32;
                for dy in -4i32..=4 {
                    for dx in -4i32..=4 {
                        let n = ((y as i32 + dy) * 128 + (x as i32 + dx)) as usize;
                        if kind[n] == 0 {
                            let d = ((dx * dx + dy * dy) as f32).sqrt();
                            if d < min_dist {
                                min_dist = d;
                            }
                        }
                    }
                }
                if min_dist <= 4.2 {
                    rim[idx] = (1.0 - min_dist / 4.4).clamp(0.0, 1.0);
                }
            }
        }
        BaseIcon { rgba, kind, rim }
    })
}

pub fn pixels(time: f32, intensity: f32, theme: DesktopTheme) -> Vec<u8> {
    let base = base_icon();
    let intensity = if intensity.is_finite() {
        intensity.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let time = if time.is_finite() {
        time.rem_euclid(3600.0)
    } else {
        0.0
    };
    let mut out = base.rgba.clone();
    if intensity <= 0.001 {
        return out;
    }

    // Roaring multi-layer inferno:
    //  - 0.25 (Embers): glowing ember bed along the bottom behind Trogdor
    //  - 0.50 (Flames): vigorous multi-tongue flames rising past the midpoint
    //  - 0.75 (Blaze): towering turbulent inferno + fiery rim light + lower foreground licks
    //  - 1.00 (Full fire): WALL-TO-WALL ENGULFED INFERNO filling the whole icon with foreground
    //    flames licking across Trogdor's tail, flanks, and corners while keeping his iconic
    //    dragon face & flexing beefy arm blazingly readable inside the fire!
    let bg_reach = 0.28 + 0.88 * intensity.powf(0.72);
    let fg_power = smoothstep(0.42, 1.0, intensity);
    // Hoist the 10-spark trajectory positions out of the 128x128 pixel loop.
    let spark_scale = smoothstep(0.45, 1.0, intensity);
    let mut sparks = [(0.0f32, 0.0f32, 0.0f32); 10];
    if spark_scale > 0.0 {
        for (s, slot) in sparks.iter_mut().enumerate() {
            let fs = s as f32;
            let spd = 0.55 + 0.25 * (fs * 17.3).sin().abs();
            let cycle = time * spd + fs * 0.173;
            let phase = cycle.fract();
            let sx = 0.14
                + 0.72
                    * ((fs * 43.1 + cycle.floor() * 11.7).sin() * 437.5)
                        .fract()
                        .abs();
            let sy = 0.18 + phase * 0.74;
            let life =
                smoothstep(0.02, 0.18, phase) * (1.0 - smoothstep(0.65, 0.98, phase)) * spark_scale;
            *slot = (sx, sy, life);
        }
    }

    for y in 0..128 {
        let v = y as f32 / 127.0;
        let h = 1.0 - v;
        for x in 0..128 {
            let idx = y * 128 + x;
            let i = idx * 4;
            let alpha = base.rgba[i + 3];
            if alpha == 0 {
                continue;
            }
            let u = x as f32 / 127.0;
            let kind = base.kind[idx];

            // Turbulent roaring background flame field spanning the full icon width.
            let sway = (value_noise(u * 3.1 + 1.4, h * 3.2 - time * 2.2) - 0.5) * 0.26 * (0.3 + h);
            let turb_a = ridged_fire((u + sway) * 4.4, h * 3.6 - time * 3.1);
            let turb_b = ridged_fire((u - sway * 0.7) * 7.8 + 4.3, h * 6.0 - time * 4.6);
            let edge_boost = 0.14 * (1.0 - ((u - 0.5) * 2.0).powi(2)).max(0.0);
            let bg_field = (bg_reach + edge_boost - h) * 1.15
                + (turb_a - 0.42) * (0.78 + 0.30 * intensity)
                + (turb_b - 0.46) * 0.36;
            let bg_density = smoothstep(0.04, 0.56, bg_field);
            // Preserve rich crimson -> blazing orange -> molten gold contrast even at intensity=1.0
            // so Full Fire looks like a roaring cinematic inferno instead of blown-out white!
            let bg_temp = (bg_density * (0.34 + 0.48 * turb_a)
                + (1.0 - h) * 0.22 * intensity
                + 0.08 * turb_b * intensity)
                .clamp(0.0, 0.96);

            let mut rgb = [
                base.rgba[i] as f32,
                base.rgba[i + 1] as f32,
                base.rgba[i + 2] as f32,
            ];

            if kind == 0 {
                // Background squircle: theme-matched embers + roaring multi-tongue flames.
                let fire_col = fire_srgb(bg_temp * (0.52 + 0.44 * intensity), theme);
                let ember_floor = intensity * intensity * (0.28 + 0.30 * (1.0 - h));
                let mix_amt = (bg_density * (0.76 + 0.24 * intensity))
                    .max(ember_floor)
                    .clamp(0.0, 1.0);
                for c in 0..3 {
                    rgb[c] = rgb[c] * (1.0 - mix_amt) + fire_col[c] * mix_amt;
                }
            } else if kind == 2 {
                // Trogdor's own flame breath supercharges in the active theme's fire palette!
                let hot_breath =
                    fire_srgb((0.58 + 0.34 * turb_b) * (0.68 + 0.30 * intensity), theme);
                let boost = if theme == DesktopTheme::Midnight {
                    0.55 + 0.42 * intensity
                } else {
                    0.22 + 0.48 * intensity
                };
                for c in 0..3 {
                    rgb[c] = rgb[c] * (1.0 - boost) + hot_breath[c] * boost;
                }
            } else {
                // Trogdor's green scales: theme-matched fire rim-lighting while dark outlines stay crisp!
                let rim = base.rim[idx];
                if rim > 0.01 && intensity > 0.25 {
                    let rim_amt = rim * smoothstep(0.25, 1.0, intensity) * (0.42 + 0.26 * turb_a);
                    let rim_col = fire_srgb(0.56 + 0.26 * intensity, theme);
                    for c in 0..3 {
                        rgb[c] = rgb[c] * (1.0 - rim_amt) + rim_col[c] * rim_amt;
                    }
                }
                // Subtle fire bounce across lower green scales only (never washing out dark ink).
                if base.rgba[i + 1] as f32 > base.rgba[i] as f32 * 1.10 {
                    let bounce = smoothstep(0.55, 1.0, intensity) * (0.08 + 0.12 * (1.0 - h));
                    let bounce_col = fire_srgb(0.58, theme);
                    for c in 0..3 {
                        rgb[c] = (rgb[c] + bounce_col[c] * 0.30 * bounce).min(255.0);
                    }
                }
            }

            // Foreground licking flames ENGULFING Trogdor at high heat (0.5..1.0)!
            if fg_power > 0.01 {
                // Protect a clear readable hero window around Trogdor's angry face & flexing beefy arm
                // while rich theme-matched flames roar across his tail, flanks, bottom, and corners!
                let face_d = (((u - 0.43) / 0.14).powi(2) + ((v - 0.29) / 0.12).powi(2)).sqrt();
                let arm_d = (((u - 0.70) / 0.17).powi(2) + ((v - 0.31) / 0.15).powi(2)).sqrt();
                let hero_protect =
                    (1.0 - smoothstep(0.75, 1.35, face_d)).max(1.0 - smoothstep(0.80, 1.40, arm_d));

                let fg_turb = ridged_fire(u * 6.4 + 9.1, h * 5.4 - time * 4.4);
                let fg_fine = ridged_fire(u * 11.2 - 3.7, h * 8.6 - time * 5.8);
                let side_wrap =
                    (1.0 - smoothstep(0.06, 0.34, u)) + (1.0 - smoothstep(0.06, 0.32, 1.0 - u));
                let bottom_surge = (0.52 * fg_power - h) * 1.45;
                let corner_lick = side_wrap * (0.62 * fg_power - h * 0.38);
                let fg_field = bottom_surge.max(corner_lick)
                    + (fg_turb - 0.43) * 0.88
                    + (fg_fine - 0.46) * 0.34
                    - hero_protect * 0.82;
                // Keep Trogdor's dark ink outline slightly crisper through foreground licks along his tail.
                let is_dark_outline = kind == 1
                    && base.rgba[i] < 28
                    && base.rgba[i + 1] < 28
                    && base.rgba[i + 2] < 28;
                let outline_damp = if is_dark_outline { 0.58 } else { 1.0 };
                let fg_alpha = smoothstep(0.10, 0.56, fg_field) * fg_power * 0.88 * outline_damp;
                if fg_alpha > 0.01 {
                    let fg_col = fire_srgb(
                        (0.36 + 0.44 * fg_turb + 0.14 * (1.0 - h)).clamp(0.0, 0.92),
                        theme,
                    );
                    for c in 0..3 {
                        rgb[c] = rgb[c] * (1.0 - fg_alpha) + fg_col[c] * fg_alpha;
                    }
                }
            }

            // Crisp flying glowing sparks across the upper half at high burn!
            if spark_scale > 0.0 {
                let spark_col = fire_srgb(0.88, theme);
                for &(sx, sy, life) in &sparks {
                    let dx = u - sx;
                    let dy = (h - sy) * 0.65;
                    let d = (dx * dx + dy * dy).sqrt();
                    if d < 0.022 {
                        let glow = (1.0 - smoothstep(0.004, 0.022, d)) * life;
                        for c in 0..3 {
                            rgb[c] = (rgb[c] + spark_col[c] * glow).min(255.0);
                        }
                    }
                }
            }

            out[i] = rgb[0].clamp(0.0, 255.0) as u8;
            out[i + 1] = rgb[1].clamp(0.0, 255.0) as u8;
            out[i + 2] = rgb[2].clamp(0.0, 255.0) as u8;
            out[i + 3] = alpha;
        }
    }
    out
}

#[cfg(target_os = "macos")]
pub fn dock(rgba: &[u8]) {
    use objc2::ClassType;
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::{MainThreadMarker, NSData};
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let mut png = vec![];
    {
        let mut encoder = png::Encoder::new(&mut png, 128, 128);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let Ok(mut writer) = encoder.write_header() else {
            return;
        };
        if writer.write_image_data(rgba).is_err() {
            return;
        }
    }
    if let Some(image) = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&png)) {
        // AppKit requires the main thread; `main` above proves that condition.
        unsafe {
            NSApplication::sharedApplication(main).setApplicationIconImage(Some(&image));
        }
    }
}

/// Iced/winit activates NSApplication even for invisible windows. Capture processes use
/// a private application subclass whose activation request is a no-op. Run these from
/// the LSUIElement render bundle so launch services also excludes them from the Dock.
#[cfg(target_os = "macos")]
pub fn prepare_capture() {
    use objc2::{
        ClassType, msg_send,
        runtime::{AnyObject, Bool, ClassBuilder, Sel},
        sel,
    };
    extern "C" fn ignore_activation(_: *mut AnyObject, _: Sel, _: Bool) {}
    let mut builder = ClassBuilder::new(
        "TrogdorCaptureApplication",
        objc2_app_kit::NSApplication::class(),
    )
    .expect("unique capture application class");
    // The method exactly matches AppKit's -(void)activateIgnoringOtherApps:(BOOL).
    unsafe {
        builder.add_method(
            sel!(activateIgnoringOtherApps:),
            ignore_activation as extern "C" fn(*mut AnyObject, Sel, Bool),
        );
    }
    let class = builder.register();
    // Initialize the singleton as our capture-only subclass before winit requests it.
    let _: *mut AnyObject = unsafe { msg_send![class, sharedApplication] };
}

#[cfg(test)]
mod tests {
    #[test]
    fn selected_brand_renders_transparent_mark_and_animated_icon() {
        use trogdor::model::DesktopTheme;
        let _ = super::mark();
        let calm = super::pixels(0., 0., DesktopTheme::Graphite);
        let burning = super::pixels(1., 1., DesktopTheme::Graphite);
        let midnight = super::pixels(1., 1., DesktopTheme::Midnight);
        assert_eq!(calm.len(), 128 * 128 * 4);
        assert_eq!(calm[3], 0);
        assert_eq!(burning[3], 0);
        assert_ne!(calm, burning);
        assert_ne!(burning, midnight);
        // At full fire (1.0), flames must reach the upper interior of the squircle (engulfed).
        let upper_fiery = (16..40)
            .flat_map(|y| (24..104).map(move |x| (y * 128 + x) * 4))
            .filter(|&i| {
                burning[i + 3] > 200
                    && burning[i] > 170
                    && u16::from(burning[i]) > u16::from(burning[i + 2]) + 80
            })
            .count();
        assert!(
            upper_fiery > 500,
            "Expected upper icon interior to be engulfed in flames, got {upper_fiery} fiery pixels"
        );
        // Midnight theme must render unmistakably blue-dominant flames in the upper interior.
        let upper_blue = (16..40)
            .flat_map(|y| (24..104).map(move |x| (y * 128 + x) * 4))
            .filter(|&i| {
                midnight[i + 3] > 200
                    && midnight[i + 2] > 170
                    && u16::from(midnight[i + 2]) > u16::from(midnight[i]) + 60
            })
            .count();
        assert!(
            upper_blue > 500,
            "Expected Midnight upper icon interior to be engulfed in blue flames, got {upper_blue} blue pixels"
        );
        if let Ok(path) = std::env::var("TROGDOR_DUMP_ICON_STRIP") {
            let stages = [0.0f32, 0.25, 0.50, 0.75, 1.0];
            let gap = 12usize;
            let w = stages.len() * 128 + (stages.len() + 1) * gap;
            let h = 128 + 2 * gap;
            let mut canvas = vec![0u8; w * h * 4];
            for px in canvas.as_chunks_mut::<4>().0 {
                *px = [24, 24, 28, 255];
            }
            for (idx, &stage) in stages.iter().enumerate() {
                let frame = super::pixels(2.7, stage, DesktopTheme::Graphite);
                let ox = gap + idx * (128 + gap);
                for y in 0..128 {
                    for x in 0..128 {
                        let si = (y * 128 + x) * 4;
                        let di = ((gap + y) * w + ox + x) * 4;
                        let a = frame[si + 3] as f32 / 255.0;
                        for c in 0..3 {
                            canvas[di + c] = (canvas[di + c] as f32 * (1.0 - a)
                                + frame[si + c] as f32 * a)
                                as u8;
                        }
                        canvas[di + 3] = 255;
                    }
                }
            }
            let file = std::fs::File::create(path).unwrap();
            let mut enc = png::Encoder::new(file, w as u32, h as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().unwrap();
            writer.write_image_data(&canvas).unwrap();
        }
    }

    #[test]
    fn tray_icons_preserve_size_alpha_and_argb_byte_order() {
        use trogdor::model::DesktopTheme;
        let rgba = super::tray_rgba(32, 0.5, DesktopTheme::Graphite);
        let argb = super::tray_argb32(32, 0.5, DesktopTheme::Graphite);
        assert_eq!(rgba.len(), 32 * 32 * 4);
        assert_eq!(argb.len(), rgba.len());
        // Corner pixel stays transparent while the dragon silhouette has solid alpha.
        assert_eq!(rgba[3], 0);
        assert!(rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 200));
        for (r, a) in rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(argb.as_chunks::<4>().0.iter())
        {
            assert_eq!(*a, [r[3], r[0], r[1], r[2]]);
        }
        // Hostile huge size must clamp cleanly without u32 overflow or OOM.
        let clamped = super::tray_rgba(u32::MAX, f32::NAN, DesktopTheme::Midnight);
        assert_eq!(clamped.len(), 512 * 512 * 4);
    }
}
