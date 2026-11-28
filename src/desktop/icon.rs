//! The OS accepts bitmaps, not a GPU surface. Keep this tiny animation at 4 fps.
pub fn pixels(time: f32, intensity: f32) -> Vec<u8> {
    let mut out = vec![0; 128 * 128 * 4];
    for y in 0..128 {
        for x in 0..128 {
            let u = x as f32 / 127.;
            let v = y as f32 / 127.;
            let i = (y * 128 + x) * 4;
            let corner = ((u - 0.5).abs() - 0.34)
                .max(0.)
                .hypot(((v - 0.5).abs() - 0.34).max(0.));
            if corner > 0.15 {
                continue;
            }
            let h = 1. - v;
            let sway = (h * 11. - time * 3.).sin() * 0.07 * h;
            let edge = (1. - ((u - 0.5 + sway) * 2.).powi(2)) * (0.3 + 0.65 * intensity) - h;
            let noise =
                (u * 23. + h * 8. + time * 2.).sin() * 0.07 + (u * 41. - time * 4.).sin() * 0.04;
            let flame = edge + noise;
            let rgb = if flame > 0. && intensity > 0.02 {
                let hot = (flame * 2.).clamp(0., 1.);
                [255., 50. + 190. * hot, 10. + 110. * hot]
            } else {
                [29., 26., 23.]
            };
            let mark = (y > 32 && y < 46 && x > 32 && x < 96)
                || ((46..94).contains(&y) && x > 57 && x < 71);
            out[i..i + 4].copy_from_slice(&if mark {
                [242, 236, 228, 255]
            } else {
                [rgb[0] as u8, rgb[1] as u8, rgb[2] as u8, 255]
            });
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
