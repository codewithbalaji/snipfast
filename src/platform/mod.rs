//! Whole-desktop capture, one module per platform. Plain `cfg` functions, no traits.

use crate::shot::Shot;

#[cfg(target_os = "linux")]
mod wayland;
#[cfg(windows)]
mod windows;
#[cfg(target_os = "linux")]
mod x11;

#[cfg(windows)]
pub use self::windows::{
    attach_console, hide_by_title, hide_frame, planted, startup, stderr_unread,
};
#[cfg(target_os = "linux")]
pub use wayland::{Cast, check_cursor_hidden, screencast};
#[cfg(target_os = "linux")]
pub use x11::monitors as x11_monitors;

pub enum CaptureError {
    #[cfg_attr(windows, allow(dead_code))] // only the Linux portal can report a cancel
    Cancelled,
    /// The silent screenshot request was refused by the permission store (not a cancel, not a picker failure).
    #[cfg_attr(windows, allow(dead_code))]
    Denied,
    /// User-facing message.
    Failed(String),
}

/// Plain text for a refused screenshot when no card is shown.
pub const DENIED: &str = "Screenshot permission denied by the desktop portal. Allow it with Settings > Screenshot permission, or see docs/daemon.md.";

/// Shown when the recording portal refuses (the screenshot refusal has its own text and card).
#[cfg(target_os = "linux")]
pub const DENIED_CAST: &str = "Screen recording permission denied by the desktop portal (see docs/daemon.md: allow screenshots for SnipFast).";

/// Inside a Flatpak sandbox (`/.flatpak-info` is a plain file, checked without following links).
#[cfg(target_os = "linux")]
pub fn flatpak() -> bool {
    std::fs::symlink_metadata("/.flatpak-info").is_ok_and(|m| m.is_file())
}

/// Same rule as winit (WAYLAND_DISPLAY set -> Wayland), so capture and window use the same server.
pub fn wayland() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some()
}

/// `window`: the caller wants a window snip. Only Wayland acts on it (GNOME picks the window in its own UI).
pub fn capture_desktop(window: bool) -> Result<Shot, CaptureError> {
    #[cfg(target_os = "linux")]
    {
        // On Wayland, x11rb would only see XWayland and return a black image.
        if wayland() {
            wayland::capture(window)
        } else {
            x11::capture()
        }
    }
    #[cfg(windows)]
    {
        let _ = window;
        windows::capture()
    }
}
