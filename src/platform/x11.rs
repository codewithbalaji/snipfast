//! X11 capture: one GetImage of the root window, monitors from RandR CRTCs (winit's order), windows from EWMH.

use super::CaptureError;
use crate::shot::{MonRect, PxRect, Shot, clamp_rect};
use image::RgbaImage;
use x11rb::connection::Connection;
use x11rb::cookie::Cookie;
use x11rb::errors::ConnectionError;
use x11rb::protocol::randr;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt, GetGeometryReply, GetPropertyReply, GetWindowAttributesReply,
    ImageFormat, ImageOrder, MapState, TranslateCoordinatesReply, Window,
};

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
    let image = bgrx_to_rgba(reply.data, w as u32, h as u32)
        .ok_or_else(|| fail("X11 returned an image of unexpected size"))?;

    let monitors = monitor_rects(&conn, screen.root, (w, h));
    let windows = Some(list_windows(&conn, screen.root, (w as u32, h as u32)));
    Ok(Shot {
        image,
        monitors,
        logical: None,
        windows,
    })
}

/// winit's monitor order (CRTC walk); any failure -> one rect for the whole root.
fn monitor_rects(conn: &impl Connection, root: Window, size: (u16, u16)) -> Vec<MonRect> {
    let mut monitors = query_crtcs(conn, root)
        .map(|c| crtc_rects(&c, size))
        .unwrap_or_default();
    if monitors.is_empty() {
        eprintln!("snip: monitor layout unavailable; treating the desktop as one monitor");
        monitors.push(MonRect {
            x: 0,
            y: 0,
            w: u32::from(size.0),
            h: u32::from(size.1),
        });
    }
    monitors
}

/// The monitors in X px (RandR, winit's order), without grabbing the screen: the video overlay and the recorder use
/// them. On a Wayland session this is XWayland's view.
#[allow(dead_code)] // WIRED-IN-RECORDER-COMMIT
pub fn monitors() -> Result<Vec<MonRect>, CaptureError> {
    let (conn, screen_num) = x11rb::connect(None).map_err(|e| {
        fail(format!(
            "Cannot open X display ({}): {e}",
            std::env::var("DISPLAY").unwrap_or_default()
        ))
    })?;
    let screen = &conn.setup().roots[screen_num];
    Ok(monitor_rects(
        &conn,
        screen.root,
        (screen.width_in_pixels, screen.height_in_pixels),
    ))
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
    // winit also drops a CRTC whose first output cannot be read or has a non-UTF-8 name; ask only for those that have one.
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
                let ok = oc.is_some_and(|c| {
                    c.reply()
                        .is_ok_and(|r| std::str::from_utf8(&r.name).is_ok())
                });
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

/// Extents are untrusted client data: only CARDINAL/32 with exactly 4 values count, each capped at 512 px.
/// Order: left, right, top, bottom.
fn prop_extents(type_ok: bool, format: u8, vals: Option<Vec<u32>>) -> [u32; 4] {
    match vals {
        Some(v) if type_ok && format == 32 && v.len() == 4 => {
            [v[0], v[1], v[2], v[3]].map(|e| e.min(512))
        }
        _ => [0; 4],
    }
}

/// Visible frame of a window as [x, y, w, h] (i64, may be off-screen): client rect plus the WM frame
/// (`net`) minus the GTK client-side shadow (`gtk`, capped at half the client per axis).
fn frame_rect(x: i16, y: i16, w: u16, h: u16, net: [u32; 4], gtk: [u32; 4]) -> [i64; 4] {
    let g = [
        gtk[0].min(w as u32 / 2),
        gtk[1].min(w as u32 / 2),
        gtk[2].min(h as u32 / 2),
        gtk[3].min(h as u32 / 2),
    ]
    .map(i64::from);
    let n = net.map(i64::from);
    [
        x as i64 - n[0] + g[0],
        y as i64 - n[2] + g[2],
        w as i64 + n[0] + n[1] - g[0] - g[1],
        h as i64 + n[2] + n[3] - g[2] - g[3],
    ]
}

/// Atoms that can be missing: `intern_atom(only_if_exists)` gives NONE (0), and a property read on it fails.
struct Atoms {
    stacking: Atom,
    net_extents: Atom,
    gtk_extents: Atom,
    state: Atom,
    hidden: Atom,
    wtype: Atom,
    desktop: Atom,
    dock: Atom,
}

fn intern_atoms(conn: &impl Connection) -> Result<Atoms, x11rb::errors::ReplyError> {
    let names: [&[u8]; 8] = [
        b"_NET_CLIENT_LIST_STACKING",
        b"_NET_FRAME_EXTENTS",
        b"_GTK_FRAME_EXTENTS",
        b"_NET_WM_STATE",
        b"_NET_WM_STATE_HIDDEN",
        b"_NET_WM_WINDOW_TYPE",
        b"_NET_WM_WINDOW_TYPE_DESKTOP",
        b"_NET_WM_WINDOW_TYPE_DOCK",
    ];
    let cookies: Vec<_> = names
        .iter()
        .map(|n| conn.intern_atom(true, n))
        .collect::<Result<_, _>>()?;
    let mut a = [0; 8];
    for (slot, c) in a.iter_mut().zip(cookies) {
        *slot = c.reply()?.atom;
    }
    let [
        stacking,
        net_extents,
        gtk_extents,
        state,
        hidden,
        wtype,
        desktop,
        dock,
    ] = a;
    Ok(Atoms {
        stacking,
        net_extents,
        gtk_extents,
        state,
        hidden,
        wtype,
        desktop,
        dock,
    })
}

/// 32-bit values of a property reply, only if it has the expected type.
fn vals32(r: Option<GetPropertyReply>, ty: impl Into<Atom>) -> (bool, u8, Option<Vec<u32>>) {
    let Some(r) = r else { return (false, 0, None) };
    (
        r.type_ == ty.into(),
        r.format,
        r.value32().map(|v| v.collect()),
    )
}

/// Requests for one window, all sent before any reply is read.
struct Pending<'c, C: Connection> {
    attrs: Cookie<'c, C, GetWindowAttributesReply>,
    geom: Cookie<'c, C, GetGeometryReply>,
    origin: Cookie<'c, C, TranslateCoordinatesReply>,
    props: [Cookie<'c, C, GetPropertyReply>; 4], // net extents, gtk extents, state, type
}

fn send<'c, C: Connection>(
    conn: &'c C,
    root: Window,
    win: Window,
    a: &Atoms,
) -> Result<Pending<'c, C>, ConnectionError> {
    let prop = |atom, ty: AtomEnum, len| conn.get_property(false, win, atom, ty, 0, len);
    Ok(Pending {
        attrs: conn.get_window_attributes(win)?,
        geom: conn.get_geometry(win)?,
        origin: conn.translate_coordinates(win, root, 0, 0)?,
        props: [
            prop(a.net_extents, AtomEnum::CARDINAL, 4)?,
            prop(a.gtk_extents, AtomEnum::CARDINAL, 4)?,
            prop(a.state, AtomEnum::ATOM, 64)?,
            prop(a.wtype, AtomEnum::ATOM, 16)?,
        ],
    })
}

/// None if the window vanished, is not viewable, is hidden, is a desktop or dock, or lies outside the image.
fn resolve<C: Connection>(p: Pending<'_, C>, a: &Atoms, img: (u32, u32)) -> Option<PxRect> {
    let attrs = p.attrs.reply().ok()?;
    let geom = p.geom.reply().ok()?;
    let origin = p.origin.reply().ok()?;
    let [net, gtk, state, wtype] = p.props.map(|c| c.reply().ok());
    if attrs.map_state != MapState::VIEWABLE {
        return None;
    }
    let has = |r, atom: Atom| {
        let (ok, fmt, v) = vals32(r, AtomEnum::ATOM);
        ok && fmt == 32 && v.is_some_and(|v| v.contains(&atom))
    };
    if has(state, a.hidden) || has(wtype.clone(), a.desktop) || has(wtype, a.dock) {
        return None;
    }
    let ext = |r: Option<GetPropertyReply>| {
        let more = r.as_ref().is_some_and(|r| r.bytes_after != 0); // more than the 4 values we asked for
        let (ok, fmt, v) = vals32(r, AtomEnum::CARDINAL);
        prop_extents(ok && !more, fmt, v)
    };
    let [x, y, w, h] = frame_rect(
        origin.dst_x,
        origin.dst_y,
        geom.width,
        geom.height,
        ext(net),
        ext(gtk),
    );
    clamp_rect(x, y, w, h, img)
}

/// Viewable top-level windows, front-most first, as frame rects in image px. Needs an EWMH window manager;
/// without one the list is empty (with a warning). Reads only geometry, map state, state, type and extents.
fn list_windows(conn: &impl Connection, root: Window, img: (u32, u32)) -> Vec<PxRect> {
    let one = || -> Option<Vec<PxRect>> {
        let a = intern_atoms(conn).ok()?;
        let list = conn
            .get_property(false, root, a.stacking, AtomEnum::WINDOW, 0, 4096)
            .ok()?
            .reply()
            .ok()?;
        let (ok, fmt, ids) = vals32(Some(list), AtomEnum::WINDOW);
        let ids = ids.filter(|_| ok && fmt == 32)?;
        // Stacking order is bottom-to-top; reverse it. A window that vanished mid-way is skipped.
        let pending: Vec<_> = ids
            .iter()
            .rev()
            .filter_map(|w| send(conn, root, *w, &a).ok())
            .collect();
        Some(
            pending
                .into_iter()
                .filter_map(|p| resolve(p, &a, img))
                .collect(),
        )
    };
    one().unwrap_or_else(|| {
        eprintln!("snip: no window list from the window manager; window mode finds nothing");
        Vec::new()
    })
}

/// Z_PIXMAP, 32 bpp, LSB-first, masks R=0xff0000 G=0xff00 B=0xff -> RGBA with alpha 255.
/// None if `data` is not exactly w*h*4 bytes.
/// Converts in place: the reply buffer becomes the image, no second full-size buffer.
pub fn bgrx_to_rgba(mut data: Vec<u8>, w: u32, h: u32) -> Option<RgbaImage> {
    if data.len() as u64 != w as u64 * h as u64 * 4 {
        return None;
    }
    for px in data.as_chunks_mut::<4>().0 {
        *px = [px[2], px[1], px[0], 255];
    }
    RgbaImage::from_raw(w, h, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitors_lists_real_rects_or_skips() {
        if x11rb::connect(None).is_err() {
            eprintln!("skipped: no X display");
            return;
        }
        let m = monitors().ok().expect("monitors");
        assert!(!m.is_empty() && m.iter().all(|r| r.w > 0 && r.h > 0));
    }

    #[test]
    fn converts_bgrx_and_forces_opaque() {
        // 2x1: B=1 G=2 R=3 X=0, then B=10 G=20 R=30 X=7
        let img = bgrx_to_rgba(vec![1, 2, 3, 0, 10, 20, 30, 7], 2, 1).unwrap();
        assert_eq!(img.as_raw(), &[3, 2, 1, 255, 30, 20, 10, 255]);
    }

    #[test]
    fn rejects_wrong_length() {
        assert!(bgrx_to_rgba(vec![0; 7], 2, 1).is_none());
        assert!(bgrx_to_rgba(vec![0; 12], 2, 1).is_none());
        assert!(bgrx_to_rgba(vec![], 0, 0).is_some());
    }

    #[test]
    fn crtc_rects_keep_order_and_skip_like_winit() {
        let c = [
            (1920, 0, 1920, 1080, 1, true), // right monitor listed first
            (0, 0, 0, 1080, 1, true),       // zero width
            (0, 0, 1920, 1080, 0, true),    // no outputs
            (0, 0, 800, 600, 1, false),     // output info unreadable or name not UTF-8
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

    #[test]
    fn prop_extents_rejects_bad_data_and_caps() {
        let v = Some(vec![1, 2, 3, 4]);
        assert_eq!(prop_extents(true, 32, v.clone()), [1, 2, 3, 4]);
        assert_eq!(prop_extents(false, 32, v.clone()), [0; 4], "wrong type");
        assert_eq!(prop_extents(true, 8, v), [0; 4], "wrong format");
        assert_eq!(
            prop_extents(true, 32, Some(vec![1, 2, 3])),
            [0; 4],
            "wrong length"
        );
        assert_eq!(prop_extents(true, 32, Some(vec![1; 5])), [0; 4]);
        assert_eq!(prop_extents(true, 32, None), [0; 4]);
        assert_eq!(
            prop_extents(true, 32, Some(vec![9999, 512, 513, 0])),
            [512, 512, 512, 0]
        );
    }

    #[test]
    fn frame_rect_none_wm_gtk_both() {
        assert_eq!(
            frame_rect(100, 50, 200, 100, [0; 4], [0; 4]),
            [100, 50, 200, 100]
        );
        // WM frame: 1 left, 2 right, 20 top (title bar), 3 bottom.
        assert_eq!(
            frame_rect(100, 50, 200, 100, [1, 2, 20, 3], [0; 4]),
            [99, 30, 203, 123]
        );
        // GTK shadow: 10 on every side is inside the client.
        assert_eq!(
            frame_rect(100, 50, 200, 100, [0; 4], [10; 4]),
            [110, 60, 180, 80]
        );
        assert_eq!(
            frame_rect(100, 50, 200, 100, [1, 2, 20, 3], [10; 4]),
            [109, 40, 183, 103]
        );
        // A client cannot claim more than half of itself per side.
        assert_eq!(frame_rect(0, 0, 100, 40, [0; 4], [512; 4]), [50, 20, 0, 0]);
        // Off-screen origin stays representable.
        assert_eq!(
            frame_rect(-300, -20, 200, 100, [0; 4], [0; 4]),
            [-300, -20, 200, 100]
        );
    }

    #[test]
    fn frame_rect_extremes_do_not_overflow_or_go_negative() {
        let r = frame_rect(
            i16::MIN,
            i16::MAX,
            u16::MAX,
            u16::MAX,
            [512; 4],
            [u32::MAX; 4],
        );
        assert_eq!(r[0], i16::MIN as i64 - 512 + 32767);
        assert!(r[2] > 0 && r[3] > 0);
        // A 1x1 client with a huge GTK shadow keeps a non-negative size.
        let r = frame_rect(0, 0, 1, 1, [0; 4], [512; 4]);
        assert!(r[2] >= 0 && r[3] >= 0);
        assert_eq!(
            prop_extents(true, 32, Some(vec![u32::MAX, 0, 1, 512])),
            [512, 0, 1, 512]
        );
    }
}
