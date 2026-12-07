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
    /// Plain values only; Windows checks the handle and fails for a window of another process.
    safe fn SetWindowDisplayAffinity(hwnd: isize, affinity: u32) -> i32;
    /// Returns the id of the thread that made the window (0 for no such window) and writes its process id.
    safe fn GetWindowThreadProcessId(hwnd: isize, process_id: &mut u32) -> u32;
    /// Pointer arguments: called only from `hide_by_title`.
    fn FindWindowW(class: *const u16, title: *const u16) -> isize;
}
#[link(name = "dwmapi")]
unsafe extern "system" {
    /// Pointer and size: called only from `dwm_set_u32`.
    fn DwmSetWindowAttribute(hwnd: isize, attribute: u32, value: *const u32, size: u32) -> i32;
}
#[link(name = "ntdll")]
unsafe extern "system" {
    /// Fills the struct (its `size` field must be set first); not subject to the manifest's version lie.
    safe fn RtlGetVersion(info: &mut OsVersionInfo) -> i32;
}
/// OSVERSIONINFOW.
#[repr(C)]
struct OsVersionInfo {
    size: u32,
    major: u32,
    minor: u32,
    build: u32,
    platform: u32,
    csd: [u16; 128],
}
const ATTACH_PARENT_PROCESS: u32 = u32::MAX;

/// First thing in main, before any DLL load, xcap call or window.
pub fn startup() {
    // Later LoadLibrary("x.dll") by bare name searches System32 only, never the exe's folder (planted DLLs).
    let _ = SetDefaultDllDirectories(0x800); // LOAD_LIBRARY_SEARCH_SYSTEM32
    // Never widen to LOAD_LIBRARY_SEARCH_DEFAULT_DIRS (0x1000): it adds the exe's folder; ocr.rs and winrec.rs guard windows-core's
    // reg-free fallback, which already uses it.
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

/// One DWM window attribute that is a 32-bit value. The result is ignored: an attribute this Windows lacks fails.
fn dwm_set_u32(hwnd: isize, attribute: u32, value: u32) {
    // SAFETY: `&value` points to a live u32 for the whole call and the size passed is that of a u32; DWM checks the
    // window handle and the attribute number itself and returns an error code for either being wrong.
    let _ = unsafe { DwmSetWindowAttribute(hwnd, attribute, &value, size_of::<u32>() as u32) };
}

/// The Windows build number (19041 is version 2004), 0 if it cannot be read.
fn build_number() -> u32 {
    let mut v = OsVersionInfo {
        size: size_of::<OsVersionInfo>() as u32,
        major: 0,
        minor: 0,
        build: 0,
        platform: 0,
        csd: [0; 128],
    };
    if RtlGetVersion(&mut v) == 0 {
        v.build
    } else {
        0
    }
}

/// Keep one of our own windows out of screen captures with WDA_EXCLUDEFROMCAPTURE, and take away what Windows 11 draws
/// around a window that leaks into a capture: the drop shadow, the rounded corners and the 1 px border colour. The
/// exclusion is only set from Windows 10 version 2004 (build 19041): before that the value is not known and Microsoft
/// documents it as acting like WDA_MONITOR (the window black in captures; not verified), so older builds are left
/// alone. The DWM attributes fail harmlessly on a Windows that lacks them. True once done.
fn hide_hwnd(hwnd: isize) -> bool {
    dwm_set_u32(hwnd, 2, 1); // DWMWA_NCRENDERING_POLICY = DWMNCRP_DISABLED (1; ENABLED is 2)
    dwm_set_u32(hwnd, 33, 1); // DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_DONOTROUND (1)
    dwm_set_u32(hwnd, 34, 0xFFFF_FFFE); // DWMWA_BORDER_COLOR = DWMWA_COLOR_NONE
    if build_number() >= 19041 {
        let _ = SetWindowDisplayAffinity(hwnd, 0x11); // WDA_EXCLUDEFROMCAPTURE
    }
    true
}

/// The window of the frame (eframe's root window, which is the recording bar) is kept out of screen captures.
pub fn hide_frame(frame: &impl winit::raw_window_handle::HasWindowHandle) -> bool {
    use winit::raw_window_handle::RawWindowHandle;
    match frame.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => hide_hwnd(h.hwnd.get()),
        _ => false,
    }
}

/// An immediate viewport has no handle we can reach, so its window is found by its exact title. The caller puts this
/// process's id in the title, and the window must belong to this process (another SnipFast could have a window with
/// the same title): anything else counts as not found. False while the window does not exist yet.
pub fn hide_by_title(title: &str) -> bool {
    let wide: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
    // SAFETY: a null class means any class; `wide` is NUL-terminated and lives past the call; FindWindowW returns 0 when
    // there is no such window. The handle is only passed on to calls that take it by value and check it (Windows
    // returns an error for a handle that is not a window).
    let hwnd = unsafe { FindWindowW(std::ptr::null(), wide.as_ptr()) };
    let mut owner = 0;
    hwnd != 0
        && GetWindowThreadProcessId(hwnd, &mut owner) != 0
        && owner == std::process::id()
        && hide_hwnd(hwnd)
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
