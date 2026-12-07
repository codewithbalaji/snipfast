//! Silent capture through the xdg-desktop-portal Screenshot interface.

use super::CaptureError;
use crate::shot::{MonRect, Shot};
use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::{PersistMode, ResponseError, Session, screenshot::Screenshot};
use ashpd::{Error, PortalError, zbus};
use futures_util::StreamExt;
use sctk::output::{OutputHandler, OutputState};
use sctk::reexports::client::protocol::wl_output::WlOutput;
use sctk::reexports::client::{Connection, QueueHandle, globals::registry_queue_init};
use sctk::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit as sctk;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use crate::APP_ID;

const NO_PORTAL: &str = "xdg-desktop-portal with a Screenshot backend is required \
(GNOME: xdg-desktop-portal-gnome, KDE: xdg-desktop-portal-kde).";

const FAILED_INTERACTIVE: &str = "Screenshot failed (the desktop portal returned an error).";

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
    .map_err(|e| map_error(e, interactive))?;
    let path = file_uri_to_path(resp.uri().as_str()).ok_or_else(|| {
        CaptureError::Failed("The desktop portal returned a non-file screenshot location.".into())
    })?;
    let meta = std::fs::symlink_metadata(&path)
        .map_err(|e| CaptureError::Failed(format!("Cannot read the portal screenshot: {e}")))?;
    if !should_delete(&meta, started) {
        // Symlink, FIFO, device or stale file: never read it, never delete it.
        eprintln!("snipfast: portal returned an unexpected file; not reading or deleting it");
        return Err(CaptureError::Failed(
            "The desktop portal returned an unexpected file.".into(),
        ));
    }
    let bytes = read_capped(&path);
    // Delete before decoding, whatever the read result was: the file holds the user's screen.
    if let Err(e) = std::fs::remove_file(&path) {
        eprintln!("snipfast: could not delete the portal temp file: {e}");
    }
    let bytes = bytes
        .map_err(|e| CaptureError::Failed(format!("Cannot read the portal screenshot: {e}")))?;
    let image = image::load_from_memory(&bytes)
        .map_err(|e| CaptureError::Failed(format!("Cannot decode the portal screenshot: {e}")))?
        .to_rgba8();
    let (w, h) = image.dimensions();
    // The interactive picker returns one cropped image, which has no relation to the monitor layout.
    let mut logical = None;
    let mut monitors = Vec::new();
    if !interactive && let Some(l) = output_rects() {
        monitors = logical_to_image_rects(&l, w, h);
        if !monitors.is_empty() {
            logical = Some(l.iter().map(|r| [r[2], r[3]]).collect());
        }
    }
    if monitors.is_empty() {
        if !interactive {
            eprintln!("snipfast: monitor layout unavailable; treating the desktop as one monitor");
        }
        monitors.push(MonRect { x: 0, y: 0, w, h });
    }
    Ok(Shot {
        image,
        monitors,
        logical,
        windows: None,
        origin: (0, 0),
    })
}

const NO_WATCH: &str = "Sound needs the desktop to report when sharing stops, and that failed; try again without sound";

/// The portal's `Session.Closed` signal (GNOME's top-bar stop, or the user revoking) on one private connection, which
/// carries only this session. The stream is made before `Start`, so an early close is queued, not lost. It holds its
/// own clone of the connection: only `Connection::close` (not a drop) ends the stream, and so the thread.
struct Watch {
    closed: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Watch {
    async fn new(conn: &zbus::Connection) -> Result<Self, zbus::Error> {
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.freedesktop.portal.Session")
            .member("Closed")
            .build()?;
        let mut stream = zbus::MessageStream::for_match_rule(rule, conn, None).await?;
        let closed = Arc::new(AtomicBool::new(false));
        let flag = closed.clone();
        let thread = thread::spawn(move || {
            if pollster::block_on(stream.next()).is_some_and(|m| m.is_ok()) {
                flag.store(true, SeqCst);
            }
        });
        Ok(Self { closed, thread })
    }

    /// Waits (bounded) for the thread; it ends once the connection is closed.
    fn join(self) -> bool {
        let start = Instant::now();
        while !self.thread.is_finished() && start.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(5));
        }
        let done = self.thread.is_finished();
        if done {
            let _ = self.thread.join();
        }
        done
    }
}

/// A running ScreenCast session (M6). Dropping it closes its own D-Bus connection (the connection itself, not one
/// reference to it), which ends the portal session and GNOME's indicator, so the owner drops it only after the
/// recorder child has exited. No `Debug`: the token is a secret.
pub struct Cast {
    conn: zbus::Connection,
    _proxy: Screencast,
    _session: Session<Screencast>,
    watch: Option<Watch>,
    /// Set when the portal reports the session closed (GNOME's stop). The video branch then ends by itself, but a
    /// running audio branch would not: the recorder must stop the child.
    pub closed: Arc<AtomicBool>,
    /// The PipeWire remote for the child's stdin. `take()` it for the spawn.
    pub fd: Option<OwnedFd>,
    pub node: u32,
    /// The stream's size in compositor-logical px (not the physical frame size).
    pub size: (i32, i32),
    /// The stream's position in compositor-logical px, if the portal reports it.
    pub pos: Option<(i32, i32)>,
    /// Restore token for the next recording; None when the host app could not be registered (no stable app id).
    pub token: Option<String>,
}

impl Drop for Cast {
    fn drop(&mut self) {
        let _ = pollster::block_on(self.conn.clone().close());
        if let Some(w) = self.watch.take() {
            w.join();
        }
    }
}

/// Shown instead of the picker when "Show the mouse cursor" is off but the desktop cannot leave the cursor out.
const NO_HIDE_CURSOR: &str =
    "This desktop cannot hide the mouse cursor. Turn on Show the mouse cursor in Settings.";

/// The portal cursor mode for the setting; None = hidden was asked for and the desktop does not offer it.
fn cursor_mode(show: bool, available: CursorMode) -> Option<CursorMode> {
    if show {
        Some(CursorMode::EMBEDDED)
    } else if available.contains(CursorMode::HIDDEN) {
        Some(CursorMode::HIDDEN)
    } else {
        None
    }
}

/// Asked when the recording bar opens with the cursor off: does the desktop offer a hidden cursor? Ok when it does, and
/// when the portal cannot be asked at all (the real start then reports that). The same refusal as `screencast`.
pub fn check_cursor_hidden() -> Result<(), CaptureError> {
    pollster::block_on(async {
        let Ok(conn) = zbus::Connection::session().await else {
            return Ok(());
        };
        let r = match Screencast::with_connection(conn.clone()).await {
            Ok(proxy) => cursor_mode(
                false,
                proxy.available_cursor_modes().await.unwrap_or_default(),
            )
            .map(|_| ())
            .ok_or_else(|| CaptureError::Failed(NO_HIDE_CURSOR.into())),
            Err(_) => Ok(()),
        };
        let _ = conn.close().await;
        r
    })
}

/// ScreenCast on its own session-bus connection: one monitor, cursor embedded or hidden (`cursor`), grant remembered
/// (ExplicitlyRevoked).
/// The restore token is used and stored only when `register_host_app` worked (without an app id GNOME asks every
/// time, spike). The PipeWire fd is returned as a CLOEXEC copy; the portal's original is closed at once.
/// `need_closed`: the caller records audio, so failing to watch for `Closed` is an error (fail closed).
pub fn screencast(
    token: Option<&str>,
    need_closed: bool,
    cursor: bool,
) -> Result<Cast, CaptureError> {
    pollster::block_on(async {
        let conn = zbus::Connection::session()
            .await
            .map_err(|e| map_cast(e.into()))?;
        let r = cast_on(&conn, token, need_closed, cursor).await;
        if r.is_err() {
            // No Cast will own the connection: close it so no portal session or watch thread is left behind.
            let _ = conn.clone().close().await;
        }
        r
    })
}

async fn cast_on(
    conn: &zbus::Connection,
    token: Option<&str>,
    need_closed: bool,
    cursor: bool,
) -> Result<Cast, CaptureError> {
    let registered = match APP_ID.parse() {
        Ok(id) => ashpd::register_host_app_with_connection(conn.clone(), id)
            .await
            .is_ok(),
        Err(_) => false,
    };
    let token = token.filter(|_| registered);
    let proxy = Screencast::with_connection(conn.clone())
        .await
        .map_err(map_cast)?;
    // Before the session and the picker: a desktop that cannot hide the cursor is refused up front. A failed read
    // counts as "cannot hide".
    let available = match cursor {
        true => CursorMode::empty(),
        false => proxy.available_cursor_modes().await.unwrap_or_default(),
    };
    let mode = cursor_mode(cursor, available)
        .ok_or_else(|| CaptureError::Failed(NO_HIDE_CURSOR.into()))?;
    let session = proxy
        .create_session(Default::default())
        .await
        .map_err(map_cast)?;
    // Before Start: a Closed that arrives early is queued.
    let watch = match Watch::new(conn).await {
        Ok(w) => Some(w),
        Err(_) if need_closed => return Err(CaptureError::Failed(NO_WATCH.into())),
        Err(_) => None,
    };
    let closed = watch
        .as_ref()
        .map_or_else(|| Arc::new(AtomicBool::new(false)), |w| w.closed.clone());
    proxy
        .select_sources(
            &session,
            SelectSourcesOptions::default()
                .set_sources(SourceType::MONITOR)
                .set_multiple(false)
                .set_cursor_mode(mode)
                .set_persist_mode(if registered {
                    PersistMode::ExplicitlyRevoked
                } else {
                    PersistMode::DoNot
                })
                .set_restore_token(token),
        )
        .await
        .and_then(|r| r.response())
        .map_err(map_cast)?;
    let streams = proxy
        .start(&session, None, Default::default())
        .await
        .and_then(|r| r.response())
        .map_err(map_cast)?;
    let [stream] = streams.streams() else {
        return Err(CaptureError::Failed(
            "Share exactly one screen, then try again".into(),
        ));
    };
    let size = stream.size().ok_or_else(|| {
        CaptureError::Failed("The desktop portal did not report the screen size".into())
    })?;
    let (node, pos, token) = (
        stream.pipe_wire_node_id(),
        stream.position(),
        streams
            .restore_token()
            .filter(|_| registered)
            .map(str::to_string),
    );
    let remote = proxy
        .open_pipe_wire_remote(&session, Default::default())
        .await
        .map_err(map_cast)?;
    let fd = remote
        .try_clone()
        .map_err(|e| CaptureError::Failed(format!("Screen recording failed: {e}")))?;
    drop(remote);
    Ok(Cast {
        conn: conn.clone(),
        _proxy: proxy,
        _session: session,
        watch,
        closed,
        fd: Some(fd),
        node,
        size,
        pos,
        token,
    })
}

/// `map_error` with the screenshot wording turned into recording wording; a dismissed picker stays `Cancelled`.
fn map_cast(e: Error) -> CaptureError {
    match map_error(e, false) {
        CaptureError::Failed(m) => {
            CaptureError::Failed(m.replacen("Screenshot", "Screen recording", 1))
        }
        CaptureError::Denied => CaptureError::Failed(super::DENIED_CAST.into()),
        c => c,
    }
}

/// Just enough state to collect the outputs; everything is dropped when `output_rects` returns.
struct Probe {
    registry: RegistryState,
    output: OutputState,
}

impl OutputHandler for Probe {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}
}

impl ProvidesRegistryState for Probe {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    sctk::registry_handlers![OutputState];
}

sctk::delegate_output!(Probe);
sctk::delegate_registry!(Probe);

/// Every output as logical [x, y, w, h] (compositor space), in the order winit enumerates monitors (the
/// global-bind order; both walk the registry the same way, not verified with mixed outputs).
/// None if `WAYLAND_SOCKET` is set (connecting would take the one-shot socket we are handed), the connection fails, there
/// are no outputs or any output lacks xdg-output logical info. Never touches output names or makes.
fn output_rects() -> Option<Vec<[i32; 4]>> {
    if std::env::var_os("WAYLAND_SOCKET").is_some() {
        return None;
    }
    let display = std::path::PathBuf::from(std::env::var_os("WAYLAND_DISPLAY")?);
    let path = if display.is_absolute() {
        display
    } else {
        std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join(display)
    };
    let conn = Connection::from_socket(std::os::unix::net::UnixStream::connect(path).ok()?).ok()?;
    let (globals, mut queue) = registry_queue_init::<Probe>(&conn).ok()?;
    let qh = queue.handle();
    // OutputState::new panics if an output global is older than wl_output v1; no layout then.
    if globals.contents().with_list(|l| {
        l.iter()
            .any(|g| g.interface == "wl_output" && g.version < 1)
    }) {
        return None;
    }
    let mut probe = Probe {
        registry: RegistryState::new(&globals),
        output: OutputState::new(&globals, &qh),
    };
    // First round trip delivers the outputs, the second their xdg-output logical position and size.
    queue.roundtrip(&mut probe).ok()?;
    queue.roundtrip(&mut probe).ok()?;
    let rects: Vec<[i32; 4]> = probe
        .output
        .outputs()
        .map(|o| {
            let i = probe.output.info(&o)?;
            let (x, y) = i.logical_position?;
            let (w, h) = i.logical_size?;
            Some([x, y, w, h])
        })
        .collect::<Option<_>>()?;
    (!rects.is_empty()).then_some(rects)
}

/// Logical output rects -> rects in the screenshot (physical px). The image covers the bounding box of the
/// outputs, so each edge is scaled by image size / box size and rounded once; neighbours share an edge, so
/// widths add up exactly. Empty if anything is degenerate (caller falls back to one whole-image rect).
fn logical_to_image_rects(l: &[[i32; 4]], img_w: u32, img_h: u32) -> Vec<MonRect> {
    let edge = |f: fn(&[i32; 4]) -> i64, pick: fn(i64, i64) -> i64| l.iter().map(f).reduce(pick);
    let (Some(x0), Some(y0), Some(x1), Some(y1)) = (
        edge(|r| r[0] as i64, i64::min),
        edge(|r| r[1] as i64, i64::min),
        edge(|r| r[0] as i64 + r[2] as i64, i64::max),
        edge(|r| r[1] as i64 + r[3] as i64, i64::max),
    ) else {
        return Vec::new();
    };
    if l.iter().any(|r| r[2] <= 0 || r[3] <= 0) || img_w == 0 || img_h == 0 {
        return Vec::new();
    }
    let scale = |v: i64, origin: i64, span: i64, px: u32| {
        ((v - origin) as f64 * px as f64 / span as f64).round() as u32
    };
    let rects: Vec<MonRect> = l
        .iter()
        .map(|r| {
            let (ax, ay) = (
                scale(r[0] as i64, x0, x1 - x0, img_w),
                scale(r[1] as i64, y0, y1 - y0, img_h),
            );
            let bx = scale(r[0] as i64 + r[2] as i64, x0, x1 - x0, img_w);
            let by = scale(r[1] as i64 + r[3] as i64, y0, y1 - y0, img_h);
            MonRect {
                x: ax,
                y: ay,
                w: bx - ax,
                h: by - ay,
            }
        })
        .collect();
    if rects.iter().any(|r| r.w < 2 || r.h < 2) {
        return Vec::new();
    }
    rects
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

/// `interactive`: GNOME's own picker ran, so a refusal there is a failure, not a missing permission.
fn map_error(e: Error, interactive: bool) -> CaptureError {
    use zbus::fdo::Error as Fdo;
    let no_portal = || CaptureError::Failed(NO_PORTAL.into());
    match e {
        Error::Response(ResponseError::Cancelled) | Error::Portal(PortalError::Cancelled(_)) => {
            CaptureError::Cancelled
        }
        // Only the silent (non-interactive) request is checked against the permission store.
        Error::Response(_) | Error::Portal(PortalError::NotAllowed(_)) if !interactive => {
            CaptureError::Denied
        }
        Error::Response(_) | Error::Portal(PortalError::NotAllowed(_)) => {
            CaptureError::Failed(FAILED_INTERACTIVE.into())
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
    fn cursor_mode_follows_the_setting() {
        let both = CursorMode::HIDDEN | CursorMode::EMBEDDED;
        assert_eq!(
            cursor_mode(true, CursorMode::empty()),
            Some(CursorMode::EMBEDDED)
        );
        assert_eq!(cursor_mode(true, both), Some(CursorMode::EMBEDDED));
        assert_eq!(cursor_mode(false, both), Some(CursorMode::HIDDEN));
        // hidden asked for, not offered (or the read failed): refuse, never record with the cursor
        assert_eq!(cursor_mode(false, CursorMode::EMBEDDED), None);
        assert_eq!(cursor_mode(false, CursorMode::empty()), None);
    }

    /// Private session-bus connections only, never the portal. None (a skipped test) without a session bus.
    fn bus() -> Option<zbus::Connection> {
        let c = pollster::block_on(zbus::Connection::session()).ok();
        if c.is_none() {
            eprintln!("skipped: no session bus");
        }
        c
    }

    #[test]
    fn closed_watch_sees_a_unicast_closed() {
        let (Some(conn), Some(other)) = (bus(), bus()) else {
            return;
        };
        let w = pollster::block_on(Watch::new(&conn)).unwrap();
        assert!(!w.closed.load(SeqCst));
        // What the portal sends: a signal addressed to the session owner's connection.
        let to = conn.unique_name().unwrap().to_string();
        pollster::block_on(other.emit_signal(
            Some(to.as_str()),
            "/org/freedesktop/portal/desktop/session/test/watch",
            "org.freedesktop.portal.Session",
            "Closed",
            &(),
        ))
        .unwrap();
        let t = Instant::now();
        while !w.closed.load(SeqCst) && t.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(w.closed.load(SeqCst), "Closed not seen");
        pollster::block_on(conn.close()).unwrap();
        assert!(w.join());
        pollster::block_on(other.close()).unwrap();
    }

    #[test]
    fn closing_the_connection_ends_the_watch_thread() {
        let Some(conn) = bus() else { return };
        let w = pollster::block_on(Watch::new(&conn)).unwrap();
        let closed = w.closed.clone();
        thread::sleep(Duration::from_millis(100)); // the thread is parked on the stream
        assert!(!w.thread.is_finished(), "ended without a signal");
        // The stream holds its own connection clone, so only close() ends it, not dropping our handle.
        pollster::block_on(conn.clone().close()).unwrap();
        assert!(w.join(), "watch thread outlived the closed connection");
        assert!(!closed.load(SeqCst), "no Closed signal was sent");
    }

    #[test]
    fn map_error_cancel_denied_and_no_portal() {
        assert!(matches!(
            map_error(Error::Response(ResponseError::Cancelled), false),
            CaptureError::Cancelled
        ));
        assert!(matches!(
            map_error(Error::Portal(PortalError::Cancelled("x".into())), true),
            CaptureError::Cancelled
        ));
        assert!(matches!(
            map_error(Error::Response(ResponseError::Other), false),
            CaptureError::Denied
        ));
        assert!(matches!(
            map_error(Error::Portal(PortalError::NotAllowed("x".into())), false),
            CaptureError::Denied
        ));
        // The GNOME picker failing is not a missing permission: no Allow card for it.
        for e in [
            Error::Response(ResponseError::Other),
            Error::Portal(PortalError::NotAllowed("x".into())),
        ] {
            match map_error(e, true) {
                CaptureError::Failed(m) => assert_eq!(m, FAILED_INTERACTIVE),
                _ => panic!("an interactive refusal must be a plain failure"),
            }
        }
        match map_cast(Error::Response(ResponseError::Other)) {
            CaptureError::Failed(m) => assert!(m.starts_with("Screen recording permission denied")),
            _ => panic!("a refused cast must be a recording failure"),
        }
        let io = std::io::Error::from(std::io::ErrorKind::NotFound);
        match map_error(
            Error::Zbus(zbus::Error::InputOutput(std::sync::Arc::new(io))),
            false,
        ) {
            CaptureError::Failed(m) => assert_eq!(m, NO_PORTAL),
            _ => panic!("a dead bus must be a failure"),
        }
        match map_error(Error::Zbus(zbus::Error::Address("bad".into())), false) {
            CaptureError::Failed(m) => assert_eq!(m, NO_PORTAL),
            _ => panic!("a bad bus address must be a failure"),
        }
    }

    #[test]
    fn read_capped_reads_files_and_refuses_directories() {
        let f = std::env::temp_dir().join(format!("snipfast-test-{}-cap", std::process::id()));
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
        let fresh = dir.join(format!("snipfast-test-{pid}-fresh"));
        let old = dir.join(format!("snipfast-test-{pid}-old"));
        let link = dir.join(format!("snipfast-test-{pid}-link"));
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

    fn mr(x: u32, y: u32, w: u32, h: u32) -> MonRect {
        MonRect { x, y, w, h }
    }

    #[test]
    fn one_monitor_at_125_percent_is_the_whole_image() {
        assert_eq!(
            logical_to_image_rects(&[[0, 0, 1536, 864]], 1920, 1080),
            vec![mr(0, 0, 1920, 1080)]
        );
    }

    #[test]
    fn side_by_side_widths_add_up_exactly() {
        // 1536 + 1280 logical px at 1.25 -> 1920 + 1600 = 3520 image px, edge shared.
        let r = logical_to_image_rects(&[[0, 0, 1536, 864], [1536, 0, 1280, 720]], 3520, 1080);
        assert_eq!(r, vec![mr(0, 0, 1920, 1080), mr(1920, 0, 1600, 900)]);
        // A scale that does not divide evenly: still no gap and no overlap.
        let r = logical_to_image_rects(&[[0, 0, 1000, 500], [1000, 0, 1000, 500]], 2501, 625);
        assert_eq!(r[0].x + r[0].w, r[1].x);
        assert_eq!(r[1].x + r[1].w, 2501);
    }

    #[test]
    fn negative_origin_and_vertical_stack() {
        let r = logical_to_image_rects(&[[0, 0, 100, 50], [-100, 0, 100, 50]], 200, 50);
        assert_eq!(
            r,
            vec![mr(100, 0, 100, 50), mr(0, 0, 100, 50)],
            "order of the input is kept"
        );
        let r = logical_to_image_rects(&[[0, 0, 100, 50], [0, 50, 100, 60]], 100, 110);
        assert_eq!(r, vec![mr(0, 0, 100, 50), mr(0, 50, 100, 60)]);
    }

    #[test]
    fn degenerate_or_empty_is_empty() {
        assert!(logical_to_image_rects(&[], 100, 100).is_empty());
        assert!(logical_to_image_rects(&[[0, 0, 0, 50]], 100, 100).is_empty());
        assert!(logical_to_image_rects(&[[0, 0, 100, -5]], 100, 100).is_empty());
        assert!(logical_to_image_rects(&[[0, 0, 100, 50]], 0, 100).is_empty());
        // A sliver that rounds to under 2 px.
        assert!(logical_to_image_rects(&[[0, 0, 1, 50], [1, 0, 3000, 50]], 300, 50).is_empty());
        let huge = [[i32::MIN, 0, i32::MAX, 10], [0, 0, i32::MAX, 10]];
        let _ = logical_to_image_rects(&huge, 100, 10); // must not panic
    }

    #[test]
    fn unordered_mixed_sizes_keep_input_order_and_tile_the_image() {
        // Compositor order is not left-to-right (seen in headless GNOME): rects follow the input order.
        let l = [[1024, 0, 800, 600], [0, 0, 1024, 600], [1824, 0, 960, 540]];
        let r = logical_to_image_rects(&l, 2784, 600);
        assert_eq!(
            r,
            vec![
                mr(1024, 0, 800, 600),
                mr(0, 0, 1024, 600),
                mr(1824, 0, 960, 540)
            ]
        );
        // Taller than the image scale allows: a sliver under 2 px is not trusted.
        assert!(
            logical_to_image_rects(&[[0, 0, 1000, 1], [0, 1, 1000, 999]], 1000, 100).is_empty()
        );
    }
}
