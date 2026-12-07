//! Windows capture through xcap: every monitor stitched into one image in physical pixels (the process is
//! per-monitor DPI aware, see `startup`), window rects from EnumWindows.
//! Never reads window titles, app names or pids, and never captures a single window.

use super::CaptureError;
use crate::shot::{self, PxRect, Shot, clamp_rect, stitch};
use std::os::windows::io::{AsRawHandle, RawHandle};
use std::path::Path;
use xcap::{Monitor, Window};

#[link(name = "kernel32")]
unsafe extern "system" {
    safe fn AttachConsole(process_id: u32) -> i32;
    safe fn SetDefaultDllDirectories(flags: u32) -> i32;
}
#[link(name = "user32")]
unsafe extern "system" {
    safe fn SetProcessDpiAwarenessContext(value: isize) -> i32; // DPI_AWARENESS_CONTEXT is pointer-sized
}
const ATTACH_PARENT_PROCESS: u32 = u32::MAX;

/// First thing in main, before any DLL load, xcap call or window.
pub fn startup() {
    // Later LoadLibrary("x.dll") by bare name searches System32 only, never the exe's folder (planted DLLs).
    let _ = SetDefaultDllDirectories(0x800); // LOAD_LIBRARY_SEARCH_SYSTEM32
    // Physical px for xcap by contract, not only by its current internals; winit's later call then fails harmlessly.
    let _ = SetProcessDpiAwarenessContext(-4); // PER_MONITOR_AWARE_V2
}

/// First of `names` present in `dir`. Only NotFound means absent: any other error (access denied, ...) fails
/// closed. symlink_metadata: broken links count too; names are case-insensitive on Windows.
pub fn planted(dir: &Path, names: &[&'static str]) -> Option<&'static str> {
    names.iter().copied().find(|n| {
        !matches!(dir.join(n).symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
    })
}

/// std may already map INVALID_HANDLE_VALUE to null (not verified), so both count as no handle.
fn missing(h: RawHandle) -> bool {
    h.is_null() || h.addr() == usize::MAX
}

/// No stderr handle: started from Explorer, a shortcut or Win+R. A script's redirect or pipe is a handle.
pub fn stderr_unread() -> bool {
    missing(std::io::stderr().as_raw_handle())
}

/// The release exe is a GUI-subsystem program (no console window). For the text commands (help, version, usage errors)
/// borrow the parent's console, but only when stdout and stderr are both missing, so a redirect or pipe is left alone.
/// GUI paths never call this. A Windows daemon must not either (Ctrl+C in that terminal would end it).
/// shortcut: the prompt may come back before the text; a separate console exe if a real CLI is needed.
pub fn attach_console() {
    if missing(std::io::stdout().as_raw_handle()) && missing(std::io::stderr().as_raw_handle()) {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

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
        // The stitch's origin is a monitor corner of the desktop, always in i32 range.
        origin: (
            i32::try_from(origin.0).unwrap_or(0),
            i32::try_from(origin.1).unwrap_or(0),
        ),
    })
}

/// Visible top-level windows, front-most first (EnumWindows order), as rects in image px.
/// Position and size only: title, app name and pid are never read.
/// Never install a `log` logger (xcap logs internals) and never call `title()`, `app_name()` or `pid()`.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planted_dll_found() {
        let dir = std::env::temp_dir().join(format!("snipfast-planted-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let names = ["Windows.Media.dll", "Windows.dll"];
        assert_eq!(planted(&dir, &names), None);
        let f = dir.join("windows.media.dll"); // lower case: NTFS is case-insensitive
        std::fs::write(&f, b"").unwrap();
        let found = planted(&dir, &names);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, Some("Windows.Media.dll"));
    }

    #[test]
    fn planted_check_treats_only_not_found_as_absent() {
        // A folder that does not exist: NotFound for every name, so none is "planted".
        let missing = std::env::temp_dir().join(format!("snipfast-none-{}", std::process::id()));
        assert_eq!(planted(&missing, &["Windows.dll"]), None);
    }
}
