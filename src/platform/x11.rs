//! X11 capture: one GetImage of the root window, monitors from RandR.

use super::CaptureError;
use crate::shot::{MonRect, Shot};
use image::RgbaImage;
use x11rb::connection::Connection;
use x11rb::protocol::randr;
use x11rb::protocol::xproto::{ConnectionExt, ImageFormat, ImageOrder};

fn fail(msg: impl std::fmt::Display) -> CaptureError {
    CaptureError::Failed(msg.to_string())
}

pub fn capture() -> Result<Shot, CaptureError> {
    let (conn, screen_num) = x11rb::connect(None).map_err(|e| {
        fail(format!(
            "Cannot open X display ({}): {e}",
            std::env::var("DISPLAY").unwrap_or_default()
        ))
    })?;
    let setup = conn.setup();
    let screen = &setup.roots[screen_num];
    let (w, h) = (screen.width_in_pixels, screen.height_in_pixels);

    // Only the common layout is supported: 24/32-bit depth, 32 bpp, LSB-first, BGRX masks.
    let visual = screen
        .allowed_depths
        .iter()
        .flat_map(|d| &d.visuals)
        .find(|v| v.visual_id == screen.root_visual);
    let bpp32 = setup
        .pixmap_formats
        .iter()
        .any(|f| f.depth == screen.root_depth && f.bits_per_pixel == 32);
    let masks_ok =
        visual.is_some_and(|v| (v.red_mask, v.green_mask, v.blue_mask) == (0xff0000, 0xff00, 0xff));
    if !matches!(screen.root_depth, 24 | 32)
        || !bpp32
        || !masks_ok
        || setup.image_byte_order != ImageOrder::LSB_FIRST
    {
        return Err(fail("Unsupported X11 pixel format"));
    }

    let reply = conn
        .get_image(ImageFormat::Z_PIXMAP, screen.root, 0, 0, w, h, !0)
        .map_err(|e| fail(format!("X11 capture failed: {e}")))?
        .reply()
        .map_err(|e| fail(format!("X11 capture failed: {e}")))?;
    let image = bgrx_to_rgba(&reply.data, w as u32, h as u32)
        .ok_or_else(|| fail("X11 returned an image of unexpected size"))?;

    // RandR order, not reordered. Any failure -> one rect for the whole root.
    let mut monitors: Vec<MonRect> = randr::get_monitors(&conn, screen.root, true)
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| {
            r.monitors
                .iter()
                .filter(|m| m.x >= 0 && m.y >= 0 && m.width > 0 && m.height > 0)
                .filter(|m| (m.x as u32) < w as u32 && (m.y as u32) < h as u32)
                .map(|m| MonRect {
                    x: m.x as u32,
                    y: m.y as u32,
                    w: (m.width as u32).min(w as u32 - m.x as u32),
                    h: (m.height as u32).min(h as u32 - m.y as u32),
                })
                .filter(|m| m.w > 0 && m.h > 0)
                .collect()
        })
        .unwrap_or_default();
    if monitors.is_empty() {
        monitors.push(MonRect {
            x: 0,
            y: 0,
            w: w as u32,
            h: h as u32,
        });
    }
    Ok(Shot {
        image,
        monitors,
        windows: None,
    })
}

/// Z_PIXMAP, 32 bpp, LSB-first, masks R=0xff0000 G=0xff00 B=0xff -> RGBA with alpha 255.
/// None if `data` is not exactly w*h*4 bytes.
pub fn bgrx_to_rgba(data: &[u8], w: u32, h: u32) -> Option<RgbaImage> {
    if data.len() as u64 != w as u64 * h as u64 * 4 {
        return None;
    }
    let mut buf = Vec::with_capacity(data.len());
    for &[b, g, r, _] in data.as_chunks::<4>().0 {
        buf.extend_from_slice(&[r, g, b, 255]);
    }
    RgbaImage::from_raw(w, h, buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_bgrx_and_forces_opaque() {
        // 2x1: B=1 G=2 R=3 X=0, then B=10 G=20 R=30 X=7
        let img = bgrx_to_rgba(&[1, 2, 3, 0, 10, 20, 30, 7], 2, 1).unwrap();
        assert_eq!(img.as_raw(), &[3, 2, 1, 255, 30, 20, 10, 255]);
    }

    #[test]
    fn rejects_wrong_length() {
        assert!(bgrx_to_rgba(&[0; 7], 2, 1).is_none());
        assert!(bgrx_to_rgba(&[0; 12], 2, 1).is_none());
        assert!(bgrx_to_rgba(&[], 0, 0).is_some());
    }
}
