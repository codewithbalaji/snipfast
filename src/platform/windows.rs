//! Windows capture through xcap: every monitor stitched into one image, window rects from EnumWindows.
//! Compile-only so far (no Windows machine); see the DPI note in the README limits.
//! Never reads window titles, app names or pids, and never captures a single window.

use super::CaptureError;
use crate::shot::{self, PxRect, Shot, clamp_rect, stitch};
use xcap::{Monitor, Window};

pub fn capture() -> Result<Shot, CaptureError> {
    let fail = |e: xcap::XCapError| CaptureError::Failed(format!("Screen capture failed: {e}"));
    // Monitor::all and winit both use EnumDisplayMonitors, so index i is winit's monitor i.
    let monitors = Monitor::all().map_err(fail)?;
    if monitors.is_empty() {
        return Err(CaptureError::Failed("No monitor found to capture.".into()));
    }
    // Size the stitched desktop from the monitor geometry first, so only what is used gets captured.
    let mut geo = Vec::with_capacity(monitors.len());
    for m in &monitors {
        geo.push((
            m.x().map_err(fail)?,
            m.y().map_err(fail)?,
            m.width().map_err(fail)?,
            m.height().map_err(fail)?,
        ));
    }
    let grab = |n: usize| {
        let mut parts = Vec::with_capacity(n);
        for (m, g) in monitors.iter().zip(&geo).take(n) {
            parts.push((g.0, g.1, m.capture_image().map_err(fail)?));
        }
        Ok::<_, CaptureError>(stitch(parts))
    };
    let all = monitors.len();
    let mut stitched = if shot::desktop_fits(&geo) {
        grab(all)?
    } else {
        None
    };
    if stitched.is_none() {
        eprintln!("snipfast: desktop too large to stitch; using monitor 0");
        stitched = grab(1)?;
    }
    let (image, mons, origin) = stitched
        .ok_or_else(|| CaptureError::Failed("Screen capture returned an unusable image.".into()))?;
    let windows = Some(window_rects(origin, image.dimensions()));
    Ok(Shot {
        image,
        monitors: mons,
        logical: None,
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
