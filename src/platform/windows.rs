//! Windows capture through xcap. M1: monitor 0 only (enumeration order), compile-only.

use super::CaptureError;
use crate::shot::{MonRect, Shot};
use xcap::Monitor;

pub fn capture() -> Result<Shot, CaptureError> {
    let fail = |e: xcap::XCapError| CaptureError::Failed(format!("Screen capture failed: {e}"));
    let monitors = Monitor::all().map_err(fail)?;
    if monitors.len() > 1 {
        eprintln!("snip: warning: multi-monitor support lands in M3; using monitor 0");
    }
    let mon = monitors
        .first()
        .ok_or_else(|| CaptureError::Failed("No monitor found to capture.".into()))?;
    let image = mon.capture_image().map_err(fail)?;
    let full = MonRect {
        x: 0,
        y: 0,
        w: image.width(),
        h: image.height(),
    };
    Ok(Shot {
        image,
        monitors: vec![full],
        windows: None,
    })
}
