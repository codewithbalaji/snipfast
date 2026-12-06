//! X11 capture: one GetImage of the root window, monitors from RandR CRTCs (winit's order).

use super::CaptureError;
use crate::shot::{MonRect, Shot, clamp_rect};
use image::RgbaImage;
use x11rb::connection::Connection;
use x11rb::protocol::randr;
use x11rb::protocol::xproto::{ConnectionExt, ImageFormat, ImageOrder, Window};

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

    // winit's monitor order (CRTC walk); any failure -> one rect for the whole root.
    let mut monitors = query_crtcs(&conn, screen.root)
        .map(|c| crtc_rects(&c, (w, h)))
        .unwrap_or_default();
    if monitors.is_empty() {
        eprintln!("snip: monitor layout unavailable; treating the desktop as one monitor");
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

/// (x, y, w, h, number of outputs, output info readable) of one CRTC.
type CrtcInfo = (i16, i16, u16, u16, usize, bool);

/// All CRTCs in the server's order (the order winit enumerates monitors in). None if any request fails.
fn query_crtcs(conn: &impl Connection, root: Window) -> Option<Vec<CrtcInfo>> {
    let crtcs = randr::get_screen_resources_current(conn, root)
        .ok()?
        .reply()
        .ok()?
        .crtcs;
    let cookies: Vec<_> = crtcs
        .iter()
        .map(|c| randr::get_crtc_info(conn, *c, x11rb::CURRENT_TIME))
        .collect::<Result<_, _>>()
        .ok()?;
    let infos: Vec<_> = cookies
        .into_iter()
        .map(|c| c.reply())
        .collect::<Result<_, _>>()
        .ok()?;
    // winit also drops a CRTC whose first output cannot be read; ask only for those that have one.
    let out_cookies: Vec<_> = infos
        .iter()
        .map(|i| {
            i.outputs
                .first()
                .and_then(|o| randr::get_output_info(conn, *o, x11rb::CURRENT_TIME).ok())
        })
        .collect();
    Some(
        infos
            .iter()
            .zip(out_cookies)
            .map(|(i, oc)| {
                let ok = oc.is_some_and(|c| c.reply().is_ok());
                (i.x, i.y, i.width, i.height, i.outputs.len(), ok)
            })
            .collect(),
    )
}

/// Monitors in winit's order: it skips a CRTC with zero size, no outputs or unreadable output info.
/// Rects are clamped to the root. If any kept rect is degenerate, the layout is not trusted: empty.
fn crtc_rects(crtcs: &[CrtcInfo], root: (u16, u16)) -> Vec<MonRect> {
    let mut out = Vec::new();
    for &(x, y, w, h, outputs, ok) in crtcs {
        if w == 0 || h == 0 || outputs == 0 || !ok {
            continue;
        }
        let Some(r) = clamp_rect(
            x.into(),
            y.into(),
            w.into(),
            h.into(),
            (root.0.into(), root.1.into()),
        ) else {
            return Vec::new();
        };
        out.push(MonRect {
            x: r.x,
            y: r.y,
            w: r.w,
            h: r.h,
        });
    }
    out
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

    #[test]
    fn crtc_rects_keep_order_and_skip_like_winit() {
        let c = [
            (1920, 0, 1920, 1080, 1, true), // right monitor listed first
            (0, 0, 0, 1080, 1, true),       // zero width
            (0, 0, 1920, 1080, 0, true),    // no outputs
            (0, 0, 800, 600, 1, false),     // output info unreadable
            (0, 0, 1920, 1080, 1, true),
        ];
        let r = crtc_rects(&c, (3840, 1080));
        assert_eq!(
            r,
            vec![
                MonRect {
                    x: 1920,
                    y: 0,
                    w: 1920,
                    h: 1080
                },
                MonRect {
                    x: 0,
                    y: 0,
                    w: 1920,
                    h: 1080
                },
            ]
        );
    }

    #[test]
    fn crtc_rects_degenerate_after_clamp_is_empty() {
        // Second CRTC lies outside the root: do not guess, let the caller use one whole-root rect.
        let c = [(0, 0, 100, 100, 1, true), (500, 0, 100, 100, 1, true)];
        assert!(crtc_rects(&c, (200, 100)).is_empty());
        assert!(crtc_rects(&[], (200, 100)).is_empty());
        let neg = [(-50, 0, 100, 100, 1, true)];
        assert_eq!(
            crtc_rects(&neg, (200, 100)),
            vec![MonRect {
                x: 0,
                y: 0,
                w: 50,
                h: 100
            }]
        );
    }
}
