//! Silent capture through the xdg-desktop-portal Screenshot interface.

use super::CaptureError;
use crate::shot::{MonRect, Shot};
use ashpd::desktop::{ResponseError, screenshot::Screenshot};
use ashpd::{Error, PortalError, zbus};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

const NO_PORTAL: &str = "xdg-desktop-portal with a Screenshot backend is required \
(GNOME: xdg-desktop-portal-gnome, KDE: xdg-desktop-portal-kde).";

/// `interactive`: GNOME's own screenshot UI picks the area or window; the Shot is then just that image.
pub fn capture(interactive: bool) -> Result<Shot, CaptureError> {
    let started = SystemTime::now();
    let resp = pollster::block_on(
        Screenshot::request()
            .interactive(interactive)
            .modal(false)
            .send(),
    )
    .and_then(|r| r.response())
    .map_err(map_error)?;
    let path = file_uri_to_path(resp.uri().as_str()).ok_or_else(|| {
        CaptureError::Failed("The desktop portal returned a non-file screenshot location.".into())
    })?;
    let meta = std::fs::symlink_metadata(&path)
        .map_err(|e| CaptureError::Failed(format!("Cannot read the portal screenshot: {e}")))?;
    if !should_delete(&meta, started) {
        // Symlink, FIFO, device or stale file: never read it, never delete it.
        eprintln!("snip: portal returned an unexpected file; not reading or deleting it");
        return Err(CaptureError::Failed(
            "The desktop portal returned an unexpected file.".into(),
        ));
    }
    let bytes = read_capped(&path);
    // Delete before decoding, whatever the read result was: the file holds the user's screen.
    if let Err(e) = std::fs::remove_file(&path) {
        eprintln!("snip: could not delete the portal temp file: {e}");
    }
    let bytes = bytes
        .map_err(|e| CaptureError::Failed(format!("Cannot read the portal screenshot: {e}")))?;
    let image = image::load_from_memory(&bytes)
        .map_err(|e| CaptureError::Failed(format!("Cannot decode the portal screenshot: {e}")))?
        .to_rgba8();
    // Wayland gives one image without geometry until M3.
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

/// Read at most 256 MiB, and only if the opened handle is a regular file (closes the check-then-open gap).
fn read_capped(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let f = std::fs::File::open(path)?;
    if !f.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let mut buf = Vec::new();
    f.take(256 << 20).read_to_end(&mut buf)?;
    Ok(buf)
}

fn map_error(e: Error) -> CaptureError {
    use zbus::fdo::Error as Fdo;
    let no_portal = || CaptureError::Failed(NO_PORTAL.into());
    match e {
        Error::Response(ResponseError::Cancelled) | Error::Portal(PortalError::Cancelled(_)) => {
            CaptureError::Cancelled
        }
        Error::Response(_) | Error::Portal(PortalError::NotAllowed(_)) => {
            CaptureError::Failed("Screenshot permission denied by the desktop portal.".into())
        }
        Error::PortalNotFound(_) => no_portal(),
        Error::Zbus(zbus::Error::FDO(f))
            if matches!(*f, Fdo::ServiceUnknown(_) | Fdo::NameHasNoOwner(_)) =>
        {
            no_portal()
        }
        // Bad or unreachable session bus address / socket.
        Error::Zbus(
            zbus::Error::InputOutput(_) | zbus::Error::Connection(..) | zbus::Error::Address(_),
        ) => no_portal(),
        other => CaptureError::Failed(format!("Screenshot failed: {other}")),
    }
}

/// "file:///home/u/Pictures/Screenshot%20x.png" -> PathBuf. None for other schemes, a non-local host or bad escapes.
pub fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path = &rest[rest.find('/')?..];
    if !matches!(&rest[..rest.len() - path.len()], "" | "localhost") {
        return None;
    }
    let mut out = Vec::with_capacity(path.len());
    let mut b = path.bytes();
    while let Some(c) = b.next() {
        if c == b'%' {
            let hex = [b.next()?, b.next()?];
            out.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            out.push(c);
        }
    }
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(&out)))
}

/// Delete only a regular file (not a symlink) modified no earlier than `started` - 2 s.
fn should_delete(meta: &std::fs::Metadata, started: SystemTime) -> bool {
    let fresh = started
        .checked_sub(Duration::from_secs(2))
        .unwrap_or(started);
    meta.file_type().is_file() && meta.modified().is_ok_and(|m| m >= fresh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_error_cancel_denied_and_no_portal() {
        assert!(matches!(
            map_error(Error::Response(ResponseError::Cancelled)),
            CaptureError::Cancelled
        ));
        assert!(matches!(
            map_error(Error::Portal(PortalError::Cancelled("x".into()))),
            CaptureError::Cancelled
        ));
        match map_error(Error::Response(ResponseError::Other)) {
            CaptureError::Failed(m) => assert!(m.contains("permission denied")),
            _ => panic!("Other must be a failure"),
        }
        let io = std::io::Error::from(std::io::ErrorKind::NotFound);
        match map_error(Error::Zbus(zbus::Error::InputOutput(std::sync::Arc::new(
            io,
        )))) {
            CaptureError::Failed(m) => assert_eq!(m, NO_PORTAL),
            _ => panic!("a dead bus must be a failure"),
        }
        match map_error(Error::Zbus(zbus::Error::Address("bad".into()))) {
            CaptureError::Failed(m) => assert_eq!(m, NO_PORTAL),
            _ => panic!("a bad bus address must be a failure"),
        }
    }

    #[test]
    fn read_capped_reads_files_and_refuses_directories() {
        let f = std::env::temp_dir().join(format!("snip-test-{}-cap", std::process::id()));
        std::fs::write(&f, b"abc").unwrap();
        assert_eq!(read_capped(&f).unwrap(), b"abc");
        std::fs::remove_file(&f).unwrap();
        assert!(read_capped(&std::env::temp_dir()).is_err());
    }

    #[test]
    fn uri_plain_and_escaped() {
        assert_eq!(
            file_uri_to_path("file:///tmp/a.png"),
            Some(PathBuf::from("/tmp/a.png"))
        );
        assert_eq!(
            file_uri_to_path("file://localhost/tmp/a%20b.png"),
            Some(PathBuf::from("/tmp/a b.png"))
        );
        // UTF-8 folder name and a raw non-UTF-8 byte
        assert_eq!(
            file_uri_to_path("file:///h/%E0%A4%9A/x"),
            Some(PathBuf::from("/h/\u{91a}/x"))
        );
        assert_eq!(
            file_uri_to_path("file:///h/%FF")
                .unwrap()
                .as_os_str()
                .as_bytes(),
            b"/h/\xff"
        );
    }

    #[test]
    fn uri_rejected() {
        let bad = [
            "https://x/a.png",
            "file://host/a.png",
            "file:relative",
            "file:///a%2",
            "file:///a%zz",
            "",
            "file://",
        ];
        for b in bad {
            assert_eq!(file_uri_to_path(b), None, "{b}");
        }
    }

    #[test]
    fn delete_only_fresh_regular_files() {
        let started = SystemTime::now();
        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let fresh = dir.join(format!("snip-test-{pid}-fresh"));
        let old = dir.join(format!("snip-test-{pid}-old"));
        let link = dir.join(format!("snip-test-{pid}-link"));
        std::fs::write(&fresh, b"x").unwrap();
        std::fs::write(&old, b"x").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(started - Duration::from_secs(60))
            .unwrap();
        std::os::unix::fs::symlink(&fresh, &link).unwrap();

        let md = |p: &std::path::Path| std::fs::symlink_metadata(p).unwrap();
        assert!(should_delete(&md(&fresh), started));
        assert!(!should_delete(&md(&old), started));
        assert!(!should_delete(&md(&link), started));
        assert!(!should_delete(&md(&dir), started));
        for p in [fresh, old, link] {
            let _ = std::fs::remove_file(p);
        }
    }
}
