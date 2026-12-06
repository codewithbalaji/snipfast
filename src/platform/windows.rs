//! Windows capture through xcap: every monitor stitched into one image, window rects from EnumWindows.
//! Compile-only so far (no Windows machine); see the DPI note in the README limits.
//! Never reads window titles, app names or pids, and never captures a single window.

use super::CaptureError;
use crate::shot::{PxRect, Shot, clamp_rect, stitch};
use xcap::{Monitor, Window};

pub fn capture() -> Result<Shot, CaptureError> {
    let fail = |e: xcap::XCapError| CaptureError::Failed(format!("Screen capture failed: {e}"));
    // Monitor::all and winit both use EnumDisplayMonitors, so index i is winit's monitor i.
    let monitors = Monitor::all().map_err(fail)?;
    if monitors.is_empty() {
        return Err(CaptureError::Failed("No monitor found to capture.".into()));
    }
    let mut parts = Vec::with_capacity(monitors.len());
    for m in &monitors {
        let (x, y) = (m.x().map_err(fail)?, m.y().map_err(fail)?);
        parts.push((x, y, m.capture_image().map_err(fail)?));
    }
    let (image, mons, origin) = match stitch(parts) {
        Some(s) => s,
        None => {
            eprintln!("snip: desktop too large to stitch; using monitor 0");
            let m = &monitors[0];
            let image = m.capture_image().map_err(fail)?;
            let mon = crate::shot::MonRect {
                x: 0,
                y: 0,
                w: image.width(),
                h: image.height(),
            };
            let origin = (m.x().map_err(fail)? as i64, m.y().map_err(fail)? as i64);
            (image, vec![mon], origin)
        }
    };
    let windows = Some(window_rects(origin, image.dimensions()));
    Ok(Shot {
        image,
        monitors: mons,
        windows,
    })
}

/// Visible top-level windows, front-most first (EnumWindows order), as rects in image px.
/// Position and size only: title, app name and pid are never read.
fn window_rects(origin: (i64, i64), img: (u32, u32)) -> Vec<PxRect> {
    let Ok(all) = Window::all() else {
        return Vec::new();
    };
    all.iter()
        .filter_map(|w| {
            if w.is_minimized().ok()? {
                return None;
            }
            let (x, y) = (w.x().ok()? as i64 - origin.0, w.y().ok()? as i64 - origin.1);
            clamp_rect(x, y, w.width().ok()?.into(), w.height().ok()?.into(), img)
        })
        .collect()
}
