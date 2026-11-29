//! Burninator Ink with discrete heat levels; unchanged Dock frames are never redrawn.
use std::{io::Cursor, sync::OnceLock};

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
pub const MARK: &[u8] =
    include_bytes!("../../assets/brand/options/02-burninator-ink/mark-transparent.png");
pub fn mark() -> iced::widget::image::Handle {
    let (w, h, pixels) = decode(MARK);
    iced::widget::image::Handle::from_rgba(w, h, pixels)
}
/// Downscale the Burninator Ink dragon mark to a square RGBA tray icon with subtle fire warmth.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn tray_rgba(size: u32, intensity: f32) -> Vec<u8> {
    static SOURCE: OnceLock<(u32, u32, Vec<u8>)> = OnceLock::new();
    let (sw, sh, src) = SOURCE.get_or_init(|| decode(MARK));
    let size = size.max(1);
    let mut out = vec![0u8; (size * size * 4) as usize];
    let intensity = intensity.clamp(0., 1.);
    for y in 0..size {
        let y0 = (y as u64 * *sh as u64 / size as u64) as u32;
        let y1 = (((y + 1) as u64 * *sh as u64).div_ceil(size as u64) as u32)
            .max(y0 + 1)
            .min(*sh);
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
            if alpha == 0 {
                continue;
            }
            let mut rgb = [
                sum[0].checked_div(sum[3]).unwrap_or(0) as u8,
                sum[1].checked_div(sum[3]).unwrap_or(0) as u8,
                sum[2].checked_div(sum[3]).unwrap_or(0) as u8,
            ];
            // Keep the green dragon silhouette crisp while warming flame accents as burn rises.
            if intensity > 0. && rgb[0] as f32 > rgb[1] as f32 * 1.1 {
                let mix = intensity * 0.45;
                let hot = [255., 112., 24.];
                for c in 0..3 {
                    rgb[c] = (rgb[c] as f32 * (1. - mix) + hot[c] * mix) as u8;
                }
            }
            out[dst] = rgb[0];
            out[dst + 1] = rgb[1];
            out[dst + 2] = rgb[2];
            out[dst + 3] = alpha;
        }
    }
    out
}
/// Convert the square tray icon to big-endian ARGB32 bytes for KDE/Ubuntu StatusNotifierItem.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn tray_argb32(size: u32, intensity: f32) -> Vec<u8> {
    let rgba = tray_rgba(size, intensity);
    let mut argb = Vec::with_capacity(rgba.len());
    for px in rgba.as_chunks::<4>().0 {
        argb.extend_from_slice(&[px[3], px[0], px[1], px[2]]);
    }
    argb
}
pub fn pixels(time: f32, intensity: f32) -> Vec<u8> {
    static BASE: OnceLock<Vec<u8>> = OnceLock::new();
    let base = BASE.get_or_init(|| {
        let (w, h, source) = decode(include_bytes!(
            "../../assets/brand/options/02-burninator-ink/icon-1024.png"
        ));
        assert_eq!((w, h), (1024, 1024));
        let mut out = vec![0; 128 * 128 * 4];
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
                    out[i + c] = sum[c].checked_div(sum[3]).unwrap_or(0) as u8;
                }
                out[i + 3] = (sum[3] / 64) as u8;
            }
        }
        out
    });
    let mut out = base.clone();
    let intensity = intensity.clamp(0., 1.);
    for y in 0..128 {
        for x in 0..128 {
            let i = (y * 128 + x) * 4;
            // Preserve the dragon's green silhouette and transparent icon corners.
            if base[i + 3] == 0 || base[i + 1] as f32 > base[i] as f32 * 1.15 {
                continue;
            }
            let u = x as f32 / 127.;
            let h = 1. - y as f32 / 127.;
            let sway = (h * 11. - time * 3.).sin() * 0.07 * h;
            let flame = (1. - ((u - 0.5 + sway) * 2.).powi(2)) * (0.2 + 0.7 * intensity) - h
                + (u * 23. + h * 8. + time * 2.).sin() * 0.05;
            let mix = (flame * 2.).clamp(0., 1.) * intensity * 0.72;
            for (c, hot) in [255., 100., 20.].into_iter().enumerate() {
                out[i + c] = (base[i + c] as f32 * (1. - mix) + hot * mix) as u8;
            }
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
        let _ = super::mark();
        let calm = super::pixels(0., 0.);
        let burning = super::pixels(1., 1.);
        assert_eq!(calm.len(), 128 * 128 * 4);
        assert_eq!(calm[3], 0);
        assert_eq!(burning[3], 0);
        assert_ne!(calm, burning);
    }

    #[test]
    fn tray_icons_preserve_size_alpha_and_argb_byte_order() {
        let rgba = super::tray_rgba(32, 0.5);
        let argb = super::tray_argb32(32, 0.5);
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
    }
}
