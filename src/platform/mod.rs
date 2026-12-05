//! Whole-desktop capture, one module per platform. Plain `cfg` functions, no traits.

use crate::shot::Shot;

#[cfg(target_os = "linux")]
mod wayland;
#[cfg(windows)]
mod windows;
#[cfg(target_os = "linux")]
mod x11;

pub enum CaptureError {
    #[cfg_attr(windows, allow(dead_code))] // only the Linux portal can report a cancel
    Cancelled,
    /// User-facing message.
    Failed(String),
}

pub fn capture_desktop() -> Result<Shot, CaptureError> {
    #[cfg(target_os = "linux")]
    {
        // On Wayland, x11rb would only see XWayland and return a black image.
        // XDG_SESSION_TYPE=x11 wins so a nested X server (Xephyr) works from inside a Wayland session.
        let x11_session = std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "x11");
        if !x11_session && std::env::var_os("WAYLAND_DISPLAY").is_some() {
            wayland::capture()
        } else {
            x11::capture()
        }
    }
    #[cfg(windows)]
    {
        windows::capture()
    }
}
