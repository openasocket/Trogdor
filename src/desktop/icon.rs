//! Burninator Ink 256×256 Retina app/Dock icon with analytical S-curved comic flame tongues,
//! discrete heat stages, and theme-matched fire palettes; unchanged Dock frames are never redrawn.
use std::{io::Cursor, sync::OnceLock};
use trogdor::model::DesktopTheme;

pub const ICON_SIZE: u32 = 256;
const ICON_PX: usize = ICON_SIZE as usize;
const DOWNSAMPLE: usize = 1024 / ICON_PX;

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
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn lerp_rgb(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

#[inline]
fn sd_rounded_box(px: f32, py: f32, half: f32, r: f32) -> f32 {
    let qx = px.abs() - (half - r);
    let qy = py.abs() - (half - r);
    let outside = qx.max(0.0).hypot(qy.max(0.0));
    let inside = qx.max(qy).min(0.0);
    outside + inside - r
}

/// Theme-matched crisp 4-band comic-luminous fire palette in sRGB `[0..255]`.
#[derive(Clone, Copy)]
struct IconFirePalette {
    halo: [f32; 3],
    band1: [f32; 3],
    band2: [f32; 3],
    band3: [f32; 3],
    band4: [f32; 3],
    pin_mid: [f32; 3],
    pin_hot: [f32; 3],
}

fn palette(theme: DesktopTheme) -> IconFirePalette {
    match theme {
        DesktopTheme::Graphite => IconFirePalette {
            halo: [92.0, 20.0, 8.0],
            band1: [200.0, 38.0, 14.0],
            band2: [242.0, 84.0, 24.0],
            band3: [255.0, 190.0, 46.0],
            band4: [255.0, 243.0, 176.0],
            pin_mid: [232.0, 75.0, 35.0],
            pin_hot: [255.0, 174.0, 46.0],
        },
        DesktopTheme::Paper => IconFirePalette {
            halo: [77.0, 16.0, 12.0],
            band1: [168.0, 30.0, 20.0],
            band2: [222.0, 70.0, 26.0],
            band3: [245.0, 176.0, 48.0],
            band4: [255.0, 232.0, 163.0],
            pin_mid: [204.0, 62.0, 26.0],
            pin_hot: [238.0, 142.0, 42.0],
        },
        DesktopTheme::Midnight => IconFirePalette {
            halo: [10.0, 30.0, 82.0],
            band1: [20.0, 75.0, 214.0],
            band2: [46.0, 162.0, 255.0],
            band3: [140.0, 228.0, 255.0],
            band4: [232.0, 250.0, 255.0],
            pin_mid: [38.0, 120.0, 232.0],
            pin_hot: [114.0, 214.0, 255.0],
        },
    }
}

/// Comic ink `#0E0C0A` used for foreground flame outlines matching `icon-master.svg`.
const COMIC_INK: [f32; 3] = [14.0, 12.0, 10.0];

/// Analytical S-curved flame tongue geometry.
#[derive(Clone, Copy)]
struct TongueSpec {
    x0: f32,
    h_base: f32,
    w_base: f32,
    height: f32,
    lean: f32,
    sway_amp: f32,
    sway_dir: f32,
    phase: f32,
    /// Relative height multipliers at the 5 discrete stages `[0.0, 0.25, 0.50, 0.75, 1.0]`.
    stage_scale: [f32; 5],
}

/// 7 background flame tongues mapped into Trogdor's open obsidian pockets in `icon-master.svg`,
/// guaranteeing 3 dark obsidian upper crown valleys even at 1.00 Full Fire!
const BG_TONGUES: [TongueSpec; 7] = [
    // B1: Far-left corner spire curling outside Trogdor's breath
    TongueSpec {
        x0: 0.14,
        h_base: 0.065,
        w_base: 0.096,
        height: 0.795,
        lean: -0.034,
        sway_amp: 0.046,
        sway_dir: 1.0,
        phase: 0.4,
        stage_scale: [0.0, 0.0, 0.52, 0.82, 1.00],
    },
    // B2: Left cathedral spire below breath (curls cleanly above breath at 1.00)
    TongueSpec {
        x0: 0.26,
        h_base: 0.065,
        w_base: 0.108,
        height: 0.775,
        lean: 0.024,
        sway_amp: 0.044,
        sway_dir: -1.0,
        phase: 1.9,
        stage_scale: [0.0, 0.30, 0.64, 0.78, 1.00],
    },
    // B3: Lower-left belly lick behind S-curve V-spikes
    TongueSpec {
        x0: 0.38,
        h_base: 0.065,
        w_base: 0.090,
        height: 0.425,
        lean: 0.028,
        sway_amp: 0.032,
        sway_dir: 1.0,
        phase: 3.1,
        stage_scale: [0.0, 0.0, 0.0, 0.85, 1.00],
    },
    // B4: Center S-hearth crown spire curling cleanly between neck spikes & fist
    TongueSpec {
        x0: 0.57,
        h_base: 0.065,
        w_base: 0.118,
        height: 0.815,
        lean: 0.072,
        sway_amp: 0.048,
        sway_dir: -1.0,
        phase: 0.9,
        stage_scale: [0.0, 0.34, 0.58, 0.84, 1.00],
    },
    // B5: Inner-right tail tongue under wings
    TongueSpec {
        x0: 0.70,
        h_base: 0.065,
        w_base: 0.094,
        height: 0.485,
        lean: 0.036,
        sway_amp: 0.036,
        sway_dir: 1.0,
        phase: 4.5,
        stage_scale: [0.0, 0.0, 0.74, 0.90, 1.00],
    },
    // B6: Right cathedral spire filling open pocket under flexing bicep
    TongueSpec {
        x0: 0.81,
        h_base: 0.065,
        w_base: 0.106,
        height: 0.665,
        lean: 0.040,
        sway_amp: 0.044,
        sway_dir: -1.0,
        phase: 2.6,
        stage_scale: [0.0, 0.32, 0.72, 0.88, 1.00],
    },
    // B7: Far-right corner spire curling cleanly outside raised fist
    TongueSpec {
        x0: 0.89,
        h_base: 0.065,
        w_base: 0.084,
        height: 0.785,
        lean: -0.030,
        sway_amp: 0.040,
        sway_dir: 1.0,
        phase: 5.2,
        stage_scale: [0.0, 0.0, 0.0, 0.82, 1.00],
    },
];

/// 3 comic-ink-outlined foreground licks anchored strictly along the very bottom tail loop
/// (active only at Blaze `0.75` and Full Fire `1.00`; never overlaps face, torso, or flexing arm!).
const FG_LICKS: [TongueSpec; 3] = [
    TongueSpec {
        x0: 0.33,
        h_base: 0.055,
        w_base: 0.082,
        height: 0.245,
        lean: 0.036,
        sway_amp: 0.026,
        sway_dir: 1.0,
        phase: 1.1,
        stage_scale: [0.0, 0.0, 0.0, 0.67, 1.00],
    },
    TongueSpec {
        x0: 0.54,
        h_base: 0.055,
        w_base: 0.090,
        height: 0.220,
        lean: -0.028,
        sway_amp: 0.028,
        sway_dir: -1.0,
        phase: 2.8,
        stage_scale: [0.0, 0.0, 0.0, 0.66, 1.00],
    },
    TongueSpec {
        x0: 0.75,
        h_base: 0.055,
        w_base: 0.080,
        height: 0.250,
        lean: -0.032,
        sway_amp: 0.026,
        sway_dir: 1.0,
        phase: 4.2,
        stage_scale: [0.0, 0.0, 0.0, 0.70, 1.00],
    },
];

/// Piecewise-linear interpolation across the 5 discrete heat stages `[0.0, 0.25, 0.50, 0.75, 1.0]`.
#[inline]
fn sample_stage(keys: [f32; 5], intensity: f32) -> f32 {
    let s = (intensity.clamp(0.0, 1.0) * 4.0).clamp(0.0, 4.0);
    let i = (s.floor() as usize).min(3);
    let f = s - i as f32;
    lerp(keys[i], keys[i + 1], f)
}

/// Row-hoisted per-tongue slice so evaluating 256 pixels across a scanline takes zero trig calls.
#[derive(Clone, Copy)]
struct TongueRowSlice {
    active: bool,
    below_base: bool,
    above_tip: bool,
    cx: f32,
    hw: f32,
    inv_slope: f32,
    dh_tip: f32,
}

impl TongueRowSlice {
    const INACTIVE: Self = Self {
        active: false,
        below_base: false,
        above_tip: false,
        cx: 0.0,
        hw: 0.0,
        inv_slope: 1.0,
        dh_tip: 1.0,
    };

    #[inline]
    fn prepare(spec: &TongueSpec, h: f32, height: f32, w_base: f32, time: f32) -> Self {
        if height <= 0.004 || w_base <= 0.002 {
            return Self::INACTIVE;
        }
        let h_base = spec.h_base;
        let h_tip = h_base + height;
        let tip_center = |t: f32| -> f32 {
            let s_curve = spec.sway_dir
                * spec.sway_amp
                * (t * std::f32::consts::TAU * 0.85 + 0.35).sin()
                * t.powf(0.85);
            let whip = spec.lean * t * t;
            let anim = 0.011 * (time * 2.8 + spec.phase).sin() * t * t;
            spec.x0 + s_curve + whip + anim
        };
        if h < h_base {
            return Self {
                active: true,
                below_base: true,
                above_tip: false,
                cx: spec.x0,
                hw: w_base,
                inv_slope: 1.0,
                dh_tip: h - h_tip,
            };
        }
        if h > h_tip {
            return Self {
                active: true,
                below_base: false,
                above_tip: true,
                cx: tip_center(1.0),
                hw: 0.0,
                inv_slope: 1.0,
                dh_tip: h - h_tip,
            };
        }
        let t = ((h - h_base) / height).clamp(0.0, 1.0);
        let cx = tip_center(t);
        let dt = 0.015;
        let dcx_dh = (tip_center((t + dt).min(1.0)) - tip_center((t - dt).max(0.0)))
            / (2.0 * dt * height).max(1e-4);
        let slope_norm = (1.0 + dcx_dh * dcx_dh).sqrt().min(2.2);
        let taper = (1.0 - t).max(0.0).powf(1.25);
        let belly = 1.0 + 0.32 * (t * std::f32::consts::PI).sin() * (1.0 - t);
        let hw = w_base * taper * belly;
        Self {
            active: true,
            below_base: false,
            above_tip: false,
            cx,
            hw,
            inv_slope: 1.0 / slope_norm,
            dh_tip: h - h_tip,
        }
    }

    #[inline]
    fn eval(&self, u: f32) -> f32 {
        if !self.active {
            return 1.0;
        }
        if self.below_base {
            return (u - self.cx).abs() - self.hw;
        }
        if self.above_tip {
            return (u - self.cx).hypot(self.dh_tip);
        }
        let sd_side = ((u - self.cx).abs() - self.hw) * self.inv_slope;
        sd_side.max(self.dh_tip)
    }
}

/// Map Trogdor's original 3-band comic breath pixels cleanly onto the active theme's fire bands.
#[inline]
fn remap_breath_pixel(rgb: [f32; 3], intensity: f32, theme: DesktopTheme) -> [f32; 3] {
    let pal = palette(theme);
    let target = if rgb[1] > 155.0 {
        lerp_rgb(pal.band3, pal.band4, smoothstep(0.55, 1.0, intensity))
    } else if rgb[0] > 210.0 && rgb[1] < 100.0 {
        pal.band2
    } else {
        pal.band1
    };
    let mix = if theme == DesktopTheme::Midnight {
        0.72 + 0.28 * intensity
    } else {
        0.18 + 0.32 * intensity
    };
    lerp_rgb(rgb, target, mix)
}

/// Crisp 3-tongue analytical flame backdrop for small tray/menu-bar icons (zero cloudy smog).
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
    let pal = palette(theme);
    let aa = (1.1 / size.max(8) as f32).clamp(0.006, 0.08);
    let tray_bg_active = intensity > 0.40;
    const TRAY_TONGUES: [TongueSpec; 3] = [
        TongueSpec {
            x0: 0.24,
            h_base: 0.08,
            w_base: 0.13,
            height: 0.72,
            lean: -0.02,
            sway_amp: 0.030,
            sway_dir: 1.0,
            phase: 0.3,
            stage_scale: [0.0, 0.0, 0.52, 0.78, 1.0],
        },
        TongueSpec {
            x0: 0.54,
            h_base: 0.08,
            w_base: 0.15,
            height: 0.76,
            lean: 0.03,
            sway_amp: 0.035,
            sway_dir: -1.0,
            phase: 1.4,
            stage_scale: [0.0, 0.0, 0.54, 0.80, 1.0],
        },
        TongueSpec {
            x0: 0.80,
            h_base: 0.08,
            w_base: 0.13,
            height: 0.70,
            lean: 0.02,
            sway_amp: 0.030,
            sway_dir: 1.0,
            phase: 2.5,
            stage_scale: [0.0, 0.0, 0.50, 0.76, 1.0],
        },
    ];
    let tray_heights: [f32; 3] = std::array::from_fn(|k| {
        TRAY_TONGUES[k].height * sample_stage(TRAY_TONGUES[k].stage_scale, intensity)
    });

    for y in 0..size {
        let y0 = (y as u64 * *sh as u64 / size as u64) as u32;
        let y1 = (((y + 1) as u64 * *sh as u64).div_ceil(size as u64) as u32)
            .max(y0 + 1)
            .min(*sh);
        let h = 1.0 - y as f32 / (size.max(2) - 1) as f32;
        let row_b1: [TongueRowSlice; 3] = std::array::from_fn(|k| {
            if tray_bg_active {
                let sp = &TRAY_TONGUES[k];
                TongueRowSlice::prepare(sp, h, tray_heights[k], sp.w_base, 0.0)
            } else {
                TongueRowSlice::INACTIVE
            }
        });
        let row_b2: [TongueRowSlice; 3] = std::array::from_fn(|k| {
            if tray_bg_active {
                let sp = &TRAY_TONGUES[k];
                TongueRowSlice::prepare(sp, h, tray_heights[k] * 0.76, sp.w_base * 0.68, 0.0)
            } else {
                TongueRowSlice::INACTIVE
            }
        });
        let row_b3: [TongueRowSlice; 3] = std::array::from_fn(|k| {
            if tray_bg_active {
                let sp = &TRAY_TONGUES[k];
                TongueRowSlice::prepare(sp, h, tray_heights[k] * 0.50, sp.w_base * 0.40, 0.0)
            } else {
                TongueRowSlice::INACTIVE
            }
        });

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
            let mut bg_rgba = [0.0f32; 4];
            if alpha < 255
                && tray_bg_active
                && (0.06..=0.94).contains(&u)
                && (0.05..=0.90).contains(&h)
            {
                let sd1 = row_b1[0]
                    .eval(u)
                    .min(row_b1[1].eval(u))
                    .min(row_b1[2].eval(u));
                let c1 = 1.0 - smoothstep(-aa, aa, sd1);
                if c1 > 0.02 {
                    let sd2 = row_b2[0]
                        .eval(u)
                        .min(row_b2[1].eval(u))
                        .min(row_b2[2].eval(u));
                    let sd3 = row_b3[0]
                        .eval(u)
                        .min(row_b3[1].eval(u))
                        .min(row_b3[2].eval(u));
                    let c2 = 1.0 - smoothstep(-aa, aa, sd2);
                    let c3 = 1.0 - smoothstep(-aa, aa, sd3);
                    let mut col = pal.band1;
                    col = lerp_rgb(col, pal.band2, c2);
                    col = lerp_rgb(col, pal.band3, c3);
                    bg_rgba = [col[0], col[1], col[2], (c1 * 255.0).clamp(0.0, 255.0)];
                }
            }
            if alpha == 0 {
                out[dst] = bg_rgba[0].clamp(0.0, 255.0) as u8;
                out[dst + 1] = bg_rgba[1].clamp(0.0, 255.0) as u8;
                out[dst + 2] = bg_rgba[2].clamp(0.0, 255.0) as u8;
                out[dst + 3] = bg_rgba[3].clamp(0.0, 255.0) as u8;
                continue;
            }
            let mut rgb = [
                sum[0].checked_div(sum[3]).unwrap_or(0) as f32,
                sum[1].checked_div(sum[3]).unwrap_or(0) as f32,
                sum[2].checked_div(sum[3]).unwrap_or(0) as f32,
            ];
            if intensity > 0.05 && rgb[0] > rgb[1] * 1.1 && rgb[0] > 110.0 {
                rgb = remap_breath_pixel(rgb, intensity, theme);
            }
            if alpha < 255 && bg_rgba[3] > 0.5 {
                let fa = alpha as f32 / 255.0;
                let ba = bg_rgba[3] / 255.0;
                let out_a = fa + ba * (1.0 - fa);
                if out_a > 1e-4 {
                    for c in 0..3 {
                        rgb[c] = (rgb[c] * fa + bg_rgba[c] * ba * (1.0 - fa)) / out_a;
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
    /// 0 = interior obsidian well, 1 = dragon body / comic ink outline, 2 = breath flame,
    /// 3 = immutable outer black squircle frame & transparent margin.
    kind: Vec<u8>,
    /// Smooth interior well mask (`0.0` outside/on outer border, `1.0` cleanly inside well).
    well_mask: Vec<f32>,
    /// Heat-reactive copper pinstripe weight (`0.0` off-pinstripe, `1.0` on pinstripe center).
    pin_weight: Vec<f32>,
    /// Sub-pixel comic ink coverage on `kind == 0` pixels bordering Trogdor's outline.
    ink_cover: Vec<f32>,
}

fn base_icon() -> &'static BaseIcon {
    static BASE: OnceLock<BaseIcon> = OnceLock::new();
    BASE.get_or_init(|| {
        let (w, h, source) = decode(include_bytes!(
            "../../assets/brand/options/02-burninator-ink/icon-1024.png"
        ));
        assert_eq!((w, h), (1024, 1024));
        let mut rgba = vec![0u8; ICON_PX * ICON_PX * 4];
        let area = (DOWNSAMPLE * DOWNSAMPLE) as u32;
        for y in 0..ICON_PX {
            for x in 0..ICON_PX {
                let mut sum = [0u32; 4];
                for dy in 0..DOWNSAMPLE {
                    for dx in 0..DOWNSAMPLE {
                        let i = ((y * DOWNSAMPLE + dy) * 1024 + x * DOWNSAMPLE + dx) * 4;
                        let a = source[i + 3] as u32;
                        for c in 0..3 {
                            sum[c] += source[i + c] as u32 * a;
                        }
                        sum[3] += a;
                    }
                }
                let i = (y * ICON_PX + x) * 4;
                for c in 0..3 {
                    rgba[i + c] = sum[c].checked_div(sum[3]).unwrap_or(0) as u8;
                }
                rgba[i + 3] = ((sum[3] + area / 2) / area) as u8;
            }
        }

        let mut well_mask = vec![0.0f32; ICON_PX * ICON_PX];
        let mut pin_weight = vec![0.0f32; ICON_PX * ICON_PX];
        let mut core = vec![0u8; ICON_PX * ICON_PX];
        let denom = (ICON_PX - 1) as f32;

        for y in 0..ICON_PX {
            let v = y as f32 / denom;
            for x in 0..ICON_PX {
                let u = x as f32 / denom;
                let idx = y * ICON_PX + x;
                let i = idx * 4;
                let alpha = rgba[i + 3];
                if alpha < 16 {
                    core[idx] = 3;
                    continue;
                }
                // Exact concentric geometry from `icon-master.svg`:
                // outer ink border outside `d_well > 0.0045`, copper pinstripe along `d_pin ~ 0`.
                let d_well = sd_rounded_box(u - 0.5, v - 0.5, 0.4326, 0.1826);
                let d_pin = sd_rounded_box(u - 0.5, v - 0.5, 0.4355, 0.1855).abs();
                well_mask[idx] = 1.0 - smoothstep(-0.0035, 0.0035, d_well);
                pin_weight[idx] = if d_pin < 0.0045 {
                    1.0 - smoothstep(0.0018, 0.0045, d_pin)
                } else {
                    0.0
                };
                // Everything strictly outside the pinstripe (outer `#0E0C0A` frame + AA edge) is immutable.
                if d_well > 0.0045 && pin_weight[idx] <= 0.001 {
                    core[idx] = 3;
                    continue;
                }
                let (r, g, b) = (rgba[i] as f32, rgba[i + 1] as f32, rgba[i + 2] as f32);
                let is_green = g > r * 1.10 && g > 55.0;
                let in_head_feature = (0.35..=0.49).contains(&u) && (0.20..=0.36).contains(&v);
                let is_white = (r > 175.0 && g > 175.0 && b > 175.0)
                    || (in_head_feature && r > 70.0 && g > 70.0 && b > 70.0);
                let is_breath = r > 120.0
                    && r > b * 1.50
                    && (0.10..=0.37).contains(&u)
                    && (0.18..=0.44).contains(&v);
                if is_breath {
                    core[idx] = 2;
                } else if is_green || is_white {
                    core[idx] = 1;
                }
            }
        }

        // Capture Trogdor's dark `#0E0C0A` comic ink outlines immediately bordering his body & breath
        // without flooding the lighter `#1B1815` charcoal interior well.
        let mut kind = core.clone();
        let mut ink_cover = vec![0.0f32; ICON_PX * ICON_PX];
        for y in 6..(ICON_PX - 6) {
            for x in 6..(ICON_PX - 6) {
                let idx = y * ICON_PX + x;
                if core[idx] != 0 {
                    continue;
                }
                let i = idx * 4;
                let r = rgba[i];
                let g = rgba[i + 1];
                let b = rgba[i + 2];
                let dark_ink = rgba[i + 3] > 200 && r < 24 && g < 22 && b < 20;
                let mut near_core_dist2 = i32::MAX;
                for dy in -5i32..=5 {
                    for dx in -5i32..=5 {
                        let d2 = dx * dx + dy * dy;
                        if d2 > 29 {
                            continue;
                        }
                        let n = ((y as i32 + dy) * ICON_PX as i32 + (x as i32 + dx)) as usize;
                        if core[n] == 1 || core[n] == 2 {
                            near_core_dist2 = near_core_dist2.min(d2);
                        }
                    }
                }
                if dark_ink && near_core_dist2 <= 21 {
                    kind[idx] = 1;
                } else if near_core_dist2 <= 29 {
                    ink_cover[idx] = 1.0 - smoothstep(16.5, 25.5, r as f32);
                }
            }
        }

        BaseIcon {
            rgba,
            kind,
            well_mask,
            pin_weight,
            ink_cover,
        }
    })
}

/// Crisp upper-obsidian spark slots (never placed over Trogdor's hero silhouette).
const SPARK_SLOTS: [(f32, f32, f32); 8] = [
    (0.19, 0.72, 0.10),
    (0.45, 0.79, 0.25),
    (0.84, 0.78, 0.40),
    (0.28, 0.84, 0.55),
    (0.68, 0.85, 0.70),
    (0.15, 0.62, 0.82),
    (0.76, 0.70, 0.18),
    (0.54, 0.86, 0.62),
];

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

    let pal = palette(theme);
    let aa = 0.0055f32;
    let h_bed = sample_stage([0.0, 0.13, 0.18, 0.22, 0.26], intensity);
    let band3_gain = smoothstep(0.32, 0.50, intensity);
    let band4_gain = sample_stage([0.0, 0.0, 0.0, 0.75, 1.00], intensity);
    let fg_gain = smoothstep(0.62, 0.76, intensity);
    let active_sparks: usize = if intensity >= 0.90 {
        8
    } else if intensity >= 0.68 {
        5
    } else if intensity >= 0.45 {
        3
    } else {
        0
    };
    let pin_reach = sample_stage([0.0, 0.34, 0.68, 1.05, 1.05], intensity);
    let pin_col = lerp_rgb(pal.pin_mid, pal.pin_hot, smoothstep(0.45, 1.0, intensity));
    let pin_strength = sample_stage([0.0, 0.55, 0.78, 0.92, 1.00], intensity);

    // Precompute spark positions once per frame.
    let mut sparks = [(0.0f32, 0.0f32); 8];
    for (k, &(sx, sy, phase)) in SPARK_SLOTS.iter().enumerate().take(active_sparks) {
        let drift_y = ((time * 0.22 + phase).fract() - 0.5) * 0.08;
        let drift_x = (time * 1.9 + phase * 9.0).sin() * 0.012;
        sparks[k] = (sx + drift_x, (sy + drift_y).clamp(0.56, 0.90));
    }

    let denom = (ICON_PX - 1) as f32;
    let bed_waves: [f32; ICON_PX] = std::array::from_fn(|x| {
        let u = x as f32 / denom;
        h_bed + 0.016 * (u * 14.0 + time * 1.6).sin() + 0.009 * (u * 23.0 - time * 2.1).cos()
    });
    let bg_heights: [f32; 7] = std::array::from_fn(|k| {
        BG_TONGUES[k].height * sample_stage(BG_TONGUES[k].stage_scale, intensity)
    });
    let fg_heights: [f32; 3] = std::array::from_fn(|k| {
        FG_LICKS[k].height * sample_stage(FG_LICKS[k].stage_scale, intensity)
    });

    for y in 0..ICON_PX {
        let v = y as f32 / denom;
        let h = 1.0 - v;

        // Hoist per-row SDF slice geometry for all 7 background tongues × 4 concentric bands.
        let b1_row: [TongueRowSlice; 7] = std::array::from_fn(|k| {
            TongueRowSlice::prepare(&BG_TONGUES[k], h, bg_heights[k], BG_TONGUES[k].w_base, time)
        });
        let b2_row: [TongueRowSlice; 7] = std::array::from_fn(|k| {
            TongueRowSlice::prepare(
                &BG_TONGUES[k],
                h,
                bg_heights[k] * 0.78,
                BG_TONGUES[k].w_base * 0.70,
                time,
            )
        });
        let b3_row: [TongueRowSlice; 7] = std::array::from_fn(|k| {
            if band3_gain > 0.01 {
                TongueRowSlice::prepare(
                    &BG_TONGUES[k],
                    h,
                    bg_heights[k] * 0.54,
                    BG_TONGUES[k].w_base * 0.43,
                    time,
                )
            } else {
                TongueRowSlice::INACTIVE
            }
        });
        let b4_row: [TongueRowSlice; 7] = std::array::from_fn(|k| {
            if band4_gain > 0.01 {
                TongueRowSlice::prepare(
                    &BG_TONGUES[k],
                    h,
                    bg_heights[k] * 0.31,
                    BG_TONGUES[k].w_base * 0.22,
                    time,
                )
            } else {
                TongueRowSlice::INACTIVE
            }
        });

        // Hoist per-row SDF slice geometry for the 3 comic-outlined bottom foreground licks.
        let fg_active_row = fg_gain > 0.01 && h < 0.34;
        let f1_row: [TongueRowSlice; 3] = std::array::from_fn(|k| {
            if fg_active_row {
                TongueRowSlice::prepare(&FG_LICKS[k], h, fg_heights[k], FG_LICKS[k].w_base, time)
            } else {
                TongueRowSlice::INACTIVE
            }
        });
        let f2_row: [TongueRowSlice; 3] = std::array::from_fn(|k| {
            if fg_active_row {
                TongueRowSlice::prepare(
                    &FG_LICKS[k],
                    h,
                    fg_heights[k] * 0.76,
                    FG_LICKS[k].w_base * 0.68,
                    time,
                )
            } else {
                TongueRowSlice::INACTIVE
            }
        });
        let f3_row: [TongueRowSlice; 3] = std::array::from_fn(|k| {
            if fg_active_row {
                TongueRowSlice::prepare(
                    &FG_LICKS[k],
                    h,
                    fg_heights[k] * 0.50,
                    FG_LICKS[k].w_base * 0.40,
                    time,
                )
            } else {
                TongueRowSlice::INACTIVE
            }
        });

        for (x, &bed_wave) in bed_waves.iter().enumerate() {
            let idx = y * ICON_PX + x;
            let kind = base.kind[idx];
            if kind == 3 {
                // Immutable outer `#0E0C0A` squircle frame & transparent margin (INV-ICON-02).
                continue;
            }
            let i = idx * 4;
            let alpha = base.rgba[i + 3];
            if alpha == 0 {
                continue;
            }
            let u = x as f32 / denom;
            let well = base.well_mask[idx];
            let mut rgb = [
                base.rgba[i] as f32,
                base.rgba[i + 1] as f32,
                base.rgba[i + 2] as f32,
            ];

            if kind == 0 {
                // Interior obsidian well: 4-band comic-luminous analytical flame tongues!
                let bg_w = well * (1.0 - base.ink_cover[idx]);
                if bg_w > 0.002 {
                    let mut sd1 = h - bed_wave;
                    let mut sd2 = h - bed_wave * 0.78;
                    let mut sd3 = h - bed_wave * 0.52;
                    let mut sd4 = h - bed_wave * 0.30;
                    for k in 0..7 {
                        sd1 = sd1.min(b1_row[k].eval(u));
                        sd2 = sd2.min(b2_row[k].eval(u));
                        if band3_gain > 0.01 {
                            sd3 = sd3.min(b3_row[k].eval(u));
                        }
                        if band4_gain > 0.01 {
                            sd4 = sd4.min(b4_row[k].eval(u));
                        }
                    }
                    let c1 = 1.0 - smoothstep(-aa, aa, sd1);
                    let c2 = 1.0 - smoothstep(-aa, aa, sd2);
                    let c3 = if band3_gain > 0.01 {
                        (1.0 - smoothstep(-aa, aa, sd3)) * band3_gain
                    } else {
                        0.0
                    };
                    let c4 = if band4_gain > 0.01 {
                        (1.0 - smoothstep(-aa, aa, sd4)) * band4_gain
                    } else {
                        0.0
                    };

                    // Subtle tight root halation strictly within ~6px outside outer tongues.
                    let halo = (1.0 - smoothstep(0.0, 0.024, sd1)) * (1.0 - c1) * 0.18 * intensity;
                    let mut fire_col = rgb;
                    if halo > 0.002 {
                        fire_col = lerp_rgb(fire_col, pal.halo, halo);
                    }
                    if c1 > 0.002 {
                        let mut flame = pal.band1;
                        flame = lerp_rgb(flame, pal.band2, c2);
                        flame = lerp_rgb(flame, pal.band3, c3);
                        flame = lerp_rgb(flame, pal.band4, c4);
                        fire_col = lerp_rgb(fire_col, flame, c1);
                    }

                    // Crisp teardrop ember sparks strictly in upper obsidian valleys (kind == 0).
                    if active_sparks > 0 && h > 0.52 && c1 < 0.15 {
                        for &(sx, sy) in sparks.iter().take(active_sparks) {
                            let dx = (u - sx) / 0.0085;
                            let dy = (h - sy) / 0.0175;
                            let d = dx.hypot(dy);
                            if d < 1.35 {
                                let rim = 1.0 - smoothstep(0.75, 1.30, d);
                                let core = 1.0 - smoothstep(0.30, 0.85, d);
                                let scol = lerp_rgb(pal.band2, pal.band3, core);
                                fire_col = lerp_rgb(fire_col, scol, rim);
                            }
                        }
                    }
                    rgb = lerp_rgb(rgb, fire_col, bg_w);
                }

                // Heat-reactive copper pinstripe climbs the inner perimeter without touching outer black frame.
                let pw = base.pin_weight[idx];
                if pw > 0.002 {
                    let climb = 1.0 - smoothstep(pin_reach - 0.12, pin_reach, h);
                    let mix = pw * climb * pin_strength;
                    if mix > 0.002 {
                        rgb = lerp_rgb(rgb, pin_col, mix);
                    }
                }
            } else if kind == 2 {
                // Trogdor's own 3-band breath flame heats up cleanly in the active theme's fire palette!
                rgb = remap_breath_pixel(rgb, intensity, theme);
            }
            // Note: `kind == 1` (Trogdor's green scales, white eye/teeth, dark `#0E0C0A` comic outline)
            // stays 100% pure and un-washed! Zero cloudy yellow/orange smudge over Trogdor!

            // Crisp `#0E0C0A`-outlined comic foreground licks ONLY along the bottom tail base at 0.75 & 1.00.
            if fg_active_row && well > 0.01 {
                let mut sd_fg1 = 1.0f32;
                let mut sd_fg2 = 1.0f32;
                let mut sd_fg3 = 1.0f32;
                for k in 0..3 {
                    sd_fg1 = sd_fg1.min(f1_row[k].eval(u));
                    sd_fg2 = sd_fg2.min(f2_row[k].eval(u));
                    sd_fg3 = sd_fg3.min(f3_row[k].eval(u));
                }
                let outline_r = 0.0088;
                let ink_alpha = (1.0 - smoothstep(outline_r - aa, outline_r + aa, sd_fg1)) * well;
                if ink_alpha > 0.002 {
                    let fill_alpha = (1.0 - smoothstep(-aa, aa, sd_fg1)) * well;
                    rgb = lerp_rgb(rgb, COMIC_INK, ink_alpha);
                    if fill_alpha > 0.002 {
                        let c2 = 1.0 - smoothstep(-aa, aa, sd_fg2);
                        let c3 = 1.0 - smoothstep(-aa, aa, sd_fg3);
                        let mut fg_col = pal.band1;
                        fg_col = lerp_rgb(fg_col, pal.band2, c2);
                        fg_col = lerp_rgb(fg_col, pal.band3, c3);
                        rgb = lerp_rgb(rgb, fg_col, fill_alpha);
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
    if rgba.len() != ICON_PX * ICON_PX * 4 {
        return;
    }
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let mut png = vec![];
    {
        let mut encoder = png::Encoder::new(&mut png, ICON_SIZE, ICON_SIZE);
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
    use super::*;

    #[test]
    fn selected_brand_renders_transparent_mark_and_crisp_256_comic_fire_stages() {
        let _ = mark();
        let base = base_icon();
        let sz = ICON_SIZE as usize;
        let calm = pixels(0., 0., DesktopTheme::Graphite);
        let stages = [0.0f32, 0.25, 0.50, 0.75, 1.0];
        let g_frames: Vec<Vec<u8>> = stages
            .iter()
            .map(|&s| pixels(0.0, s, DesktopTheme::Graphite))
            .collect();
        let midnight = pixels(0.0, 1.0, DesktopTheme::Midnight);
        let paper = pixels(0.0, 1.0, DesktopTheme::Paper);

        // INV-ICON-01: exact 256×256 RGBA length + hostile NaN/Inf/extreme sanitization.
        assert_eq!(calm.len(), sz * sz * 4);
        assert_eq!(
            pixels(f32::NAN, f32::INFINITY, DesktopTheme::Graphite).len(),
            sz * sz * 4
        );
        assert_eq!(
            pixels(f32::INFINITY, f32::NAN, DesktopTheme::Midnight),
            calm
        );
        assert_eq!(pixels(f32::NEG_INFINITY, -1e9, DesktopTheme::Paper), calm);
        assert_eq!(pixels(1e9, 1e9, DesktopTheme::Graphite).len(), sz * sz * 4);

        // Regression guard for inverted smoothstep on `ink_cover`: `#1B1815` obsidian well pixels
        // (`r >= 26`) must have ~0 ink cover (zero dark moat!), while dark AA outline pixels
        // (`r <= 20`) within the halo keep high ink cover.
        let mut well_border_checked = 0usize;
        let mut dark_aa_checked = 0usize;
        for (idx, &k) in base.kind.iter().enumerate() {
            if k != 0 {
                continue;
            }
            let r = calm[idx * 4];
            if r >= 26 {
                assert!(
                    base.ink_cover[idx] < 0.05,
                    "obsidian well pixel r={r} must not be masked by ink_cover (got {})",
                    base.ink_cover[idx]
                );
                well_border_checked += 1;
            } else if r <= 20 && base.ink_cover[idx] > 0.5 {
                dark_aa_checked += 1;
            }
        }
        assert!(well_border_checked > 5_000);
        assert!(dark_aa_checked > 0, "expected dark AA ink halo pixels");

        // Regression guard for IEEE-754 `h == h_base + height` rounding edge in TongueRowSlice.
        let edge_slice = TongueRowSlice::prepare(
            &FG_LICKS[0],
            1.0 - 215.0 / 255.0,
            f32::from_bits(0x3dd0_9d78),
            FG_LICKS[0].w_base,
            0.0,
        );
        assert!(!edge_slice.hw.is_nan(), "clamped t must never yield NaN hw");
        assert!(edge_slice.eval(0.0) > 0.0);

        // INV-ICON-02: transparent corners, identical alpha across stages, immutable outer frame.
        for frame in g_frames.iter().chain([&midnight, &paper]) {
            for &(cx, cy) in &[(0, 0), (sz - 1, 0), (0, sz - 1), (sz - 1, sz - 1)] {
                assert_eq!(frame[(cy * sz + cx) * 4 + 3], 0);
            }
            for (idx, &k) in base.kind.iter().enumerate() {
                let i = idx * 4;
                assert_eq!(frame[i + 3], calm[i + 3]);
                if k == 3 {
                    assert_eq!(&frame[i..i + 4], &calm[i..i + 4]);
                }
            }
        }

        // INV-ICON-03: Trogdor's upper/mid green torso & eye stay 100% pure (zero yellow wash!).
        let mut pure_green_checked = 0usize;
        let mut pure_white_checked = 0usize;
        for y in 40..160 {
            for x in 70..210 {
                let idx = y * sz + x;
                if base.kind[idx] != 1 {
                    continue;
                }
                let i = idx * 4;
                let (cr, cg, cb) = (calm[i], calm[i + 1], calm[i + 2]);
                if cg as f32 > cr as f32 * 1.15 && cg > 100 {
                    pure_green_checked += 1;
                    assert_eq!(&g_frames[4][i..i + 3], &calm[i..i + 3]);
                    assert_eq!(&midnight[i..i + 3], &calm[i..i + 3]);
                } else if cr > 180 && cg > 180 && cb > 180 {
                    pure_white_checked += 1;
                    assert_eq!(&g_frames[4][i..i + 3], &calm[i..i + 3]);
                }
            }
        }
        assert!(
            pure_green_checked > 1_000,
            "expected crisp green hero pixels"
        );
        assert!(
            pure_white_checked > 15,
            "expected crisp white eye/teeth pixels"
        );

        // INV-ICON-04: strict 5-stage monotonic fiery pixel growth + upper dark obsidian valleys!
        let count_fiery = |frame: &[u8]| -> usize {
            (0..(sz * sz))
                .filter(|&idx| {
                    base.kind[idx] == 0
                        && base.well_mask[idx] > 0.9
                        && base.pin_weight[idx] <= 0.01
                        && frame[idx * 4 + 3] > 200
                        && frame[idx * 4] > 150
                        && u16::from(frame[idx * 4]) > u16::from(frame[idx * 4 + 2]) + 70
                })
                .count()
        };
        let counts: Vec<usize> = g_frames.iter().map(|f| count_fiery(f)).collect();
        assert_eq!(counts[0], 0);
        for w in counts.windows(2) {
            assert!(
                w[0] < w[1],
                "expected strictly increasing fiery pixels across stages, got {counts:?}"
            );
        }

        // Upper interior must have bold flames AND crisp dark obsidian valleys (blocks cloudy soup!).
        let upper_fiery = (32..80)
            .flat_map(|y| (32..224).map(move |x| (y * sz + x) * 4))
            .filter(|&i| {
                g_frames[4][i + 3] > 200
                    && g_frames[4][i] > 170
                    && u16::from(g_frames[4][i]) > u16::from(g_frames[4][i + 2]) + 80
            })
            .count();
        assert!(
            upper_fiery > 800,
            "Expected bold upper flame spires at Full Fire, got {upper_fiery}"
        );
        let upper_obsidian_valleys = (24..70)
            .flat_map(|y| (50..210).map(move |x| y * sz + x))
            .filter(|&idx| {
                base.kind[idx] == 0
                    && g_frames[4][idx * 4] < 48
                    && g_frames[4][idx * 4 + 1] < 40
                    && g_frames[4][idx * 4 + 2] < 40
            })
            .count();
        assert!(
            upper_obsidian_valleys > 1_200,
            "Expected crisp dark obsidian valleys between flame tips (zero cloudy soup), got {upper_obsidian_valleys}"
        );

        // Midnight theme renders unmistakably blue-dominant spires in the upper interior.
        let upper_blue = (32..80)
            .flat_map(|y| (32..224).map(move |x| (y * sz + x) * 4))
            .filter(|&i| {
                midnight[i + 3] > 200
                    && midnight[i + 2] > 170
                    && u16::from(midnight[i + 2]) > u16::from(midnight[i]) + 60
            })
            .count();
        assert!(
            upper_blue > 800,
            "Expected bold Midnight blue upper flame spires, got {upper_blue}"
        );

        // Optional visual proof dump: 3 themes × 5 stages (256×256) + 64×64 actual Dock-size row.
        if let Ok(path) = std::env::var("TROGDOR_DUMP_ICON_STRIP") {
            let themes = [
                DesktopTheme::Graphite,
                DesktopTheme::Midnight,
                DesktopTheme::Paper,
            ];
            let gap = 16usize;
            let thumb = 64usize;
            let w = stages.len() * sz + (stages.len() + 1) * gap;
            let h = themes.len() * (sz + gap) + thumb + 2 * gap;
            let mut canvas = vec![0u8; w * h * 4];
            for px in canvas.as_chunks_mut::<4>().0 {
                *px = [24, 24, 28, 255];
            }
            let blit = |canvas: &mut [u8], frame: &[u8], ox: usize, oy: usize, scale_div: usize| {
                let dst_s = sz / scale_div;
                for y in 0..dst_s {
                    for x in 0..dst_s {
                        let mut sum = [0u32; 4];
                        let n = (scale_div * scale_div) as u32;
                        for dy in 0..scale_div {
                            for dx in 0..scale_div {
                                let si = ((y * scale_div + dy) * sz + (x * scale_div + dx)) * 4;
                                for c in 0..4 {
                                    sum[c] += frame[si + c] as u32;
                                }
                            }
                        }
                        let a = (sum[3] / n) as f32 / 255.0;
                        let di = ((oy + y) * w + ox + x) * 4;
                        for c in 0..3 {
                            let fg = (sum[c] / n) as f32;
                            canvas[di + c] = (canvas[di + c] as f32 * (1.0 - a) + fg * a)
                                .clamp(0.0, 255.0)
                                as u8;
                        }
                        canvas[di + 3] = 255;
                    }
                }
            };
            for (row_idx, &theme) in themes.iter().enumerate() {
                let oy = gap + row_idx * (sz + gap);
                for (col_idx, &stage) in stages.iter().enumerate() {
                    let frame = pixels(0.0, stage, theme);
                    let ox = gap + col_idx * (sz + gap);
                    blit(&mut canvas, &frame, ox, oy, 1);
                    if theme == DesktopTheme::Graphite {
                        let ty = gap + themes.len() * (sz + gap);
                        let tx = ox + (sz - thumb) / 2;
                        blit(&mut canvas, &frame, tx, ty, 4);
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
        let rgba = tray_rgba(32, 0.75, DesktopTheme::Graphite);
        let argb = tray_argb32(32, 0.75, DesktopTheme::Graphite);
        assert_eq!(rgba.len(), 32 * 32 * 4);
        assert_eq!(argb.len(), rgba.len());
        // Corner pixel stays transparent while the dragon + crisp flame tongues have solid alpha.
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
        let clamped = tray_rgba(u32::MAX, f32::NAN, DesktopTheme::Midnight);
        assert_eq!(clamped.len(), 512 * 512 * 4);
    }
}
