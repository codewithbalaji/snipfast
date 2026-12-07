//! The SnipFast icon, embedded from assets/brand (rendered from snipfast.svg): window icon and tray pixmaps.
use eframe::egui;
use std::sync::{Arc, OnceLock};

const PNG_256: &[u8] = include_bytes!("../assets/brand/snipfast-256.png");
#[cfg(target_os = "linux")]
const PNG_TRAY: [&[u8]; 3] = [
    include_bytes!("../assets/brand/snipfast-64.png"),
    include_bytes!("../assets/brand/snipfast-32.png"),
    include_bytes!("../assets/brand/snipfast-16.png"),
];

fn decode(png: &[u8]) -> Option<image::RgbaImage> {
    image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .ok()
        .map(|i| i.into_rgba8())
}

/// For `ViewportBuilder::with_icon`. Not set on Wayland by winit (the compositor uses the .desktop file for `APP_ID`).
pub fn window_icon() -> Arc<egui::IconData> {
    // cached: the overlay builds its viewport every frame
    static ICON: OnceLock<Arc<egui::IconData>> = OnceLock::new();
    ICON.get_or_init(|| {
        let img = decode(PNG_256).expect("embedded icon is a valid PNG");
        Arc::new(egui::IconData {
            width: img.width(),
            height: img.height(),
            rgba: img.into_raw(),
        })
    })
    .clone()
}

/// Tray pixmaps, ARGB32 in network byte order (A, R, G, B per pixel).
#[cfg(target_os = "linux")]
pub fn tray_icons() -> Vec<ksni::Icon> {
    PNG_TRAY
        .iter()
        .filter_map(|p| decode(p))
        .map(|img| ksni::Icon {
            width: img.width() as i32,
            height: img.height() as i32,
            data: img
                .pixels()
                .flat_map(|p| [p[3], p[0], p[1], p[2]])
                .collect(),
        })
        .collect()
}

/// The Windows tray icon (RGBA): the 32 px PNG, scaled by the shell.
/// shortcut: one 32 px icon scaled by the shell; ship per-DPI sizes if blurry.
#[cfg(windows)]
pub fn tray_icon_rgba() -> image::RgbaImage {
    decode(include_bytes!("../assets/brand/snipfast-32.png")).expect("embedded icon is a valid PNG")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_icon_is_256_rgba_with_transparent_corner() {
        let i = window_icon();
        assert_eq!((i.width, i.height), (256, 256));
        assert_eq!(i.rgba.len(), 256 * 256 * 4);
        assert_eq!(i.rgba[3], 0, "tile corner is transparent");
        let mid = (128 * 256 + 128) * 4;
        assert_eq!(i.rgba[mid + 3], 255, "centre is opaque");
    }

    #[cfg(windows)]
    #[test]
    fn tray_icon_is_32_rgba() {
        let i = tray_icon_rgba();
        assert_eq!((i.width(), i.height()), (32, 32));
        assert_eq!(i.as_raw().len(), 32 * 32 * 4);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn tray_icons_are_argb() {
        let t = tray_icons();
        assert_eq!(t.iter().map(|i| i.width).collect::<Vec<_>>(), [64, 32, 16]);
        for i in &t {
            assert_eq!(i.data.len() as i32, i.width * i.height * 4);
            assert_eq!(i.data[0], 0, "corner alpha first byte");
        }
        // centre pixel is the white bolt or orange tile: opaque
        let c = &t[0];
        let mid = ((32 * 64 + 32) * 4) as usize;
        assert_eq!(c.data[mid], 255);
    }
}
