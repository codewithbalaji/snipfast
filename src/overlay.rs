//! Frozen, dimmed overlay: one borderless fullscreen window per monitor (same state, one `ui` call each),
//! crosshair, a floating toolbar on monitor 0, rect / window / freeform / full selection.
use crate::Mode;
use crate::shot::{
    MonRect, PxRect, Selection, Shot, full_rect, rect_from_drag, tex_image, tex_limit, window_at,
};
use crate::ui;
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Id, Key, Pos2, Rect, Sense, Shape, Stroke,
    StrokeKind,
};

pub enum OverlayResult {
    None,
    Cancel,
    /// `mon` = the monitor the selection is relative to; `ppp` = that viewport's scale (for the log line).
    Done {
        sel: Selection,
        mon: MonRect,
        ppp: f32,
    },
    /// Window clicked on a platform that cannot list windows (Wayland): hand off to GNOME's picker.
    WindowPortal,
    /// The photo/video toggle: restart the capture in this mode (Rect for photo, Video).
    Switch(Mode),
}

enum Drag {
    Rect { a: Pos2, b: Pos2 },
    Free(Vec<Pos2>),
}

pub struct OverlayState {
    mons: Vec<MonRect>,
    /// Wayland: each monitor's compositor-logical size (pt), same order as `mons`.
    logical: Option<Vec<[i32; 2]>>,
    tex: Vec<Option<egui::TextureHandle>>,
    mode: Mode,
    /// The drag belongs to the viewport (monitor index) it started in.
    drag: Option<(usize, Drag)>,
    /// Window under the pointer in Window mode, image px. A click snips exactly this rect.
    hover: Option<PxRect>,
    /// Window is offered (false on Wayland when clipboard_history is off, see `window_allowed`).
    window_ok: bool,
    warned: bool,
    /// Per monitor: since when its size has been unknown or mismatched. Reset on a match; the warning
    /// waits 1 s because winit reports the size (and on Wayland the fractional scale) a frame or two late.
    bad_since: Vec<Option<std::time::Instant>>,
    /// The windows are X11 windows (video, also under XWayland) while the session is Wayland: sizes are then in X px,
    /// not the compositor's logical size.
    ui_x11: bool,
}

impl OverlayState {
    pub fn new(
        mons: Vec<MonRect>,
        logical: Option<Vec<[i32; 2]>>,
        mode: Mode,
        window_ok: bool,
    ) -> Self {
        // Full never draws a drag, the toolbar button snips at once; start in Rect.
        let mode = match mode {
            Mode::Full => Mode::Rect,
            Mode::Window if !window_ok => Mode::Rect,
            m => m,
        };
        OverlayState {
            tex: vec![None; mons.len()],
            bad_since: vec![None; mons.len()],
            mons,
            logical,
            mode,
            drag: None,
            hover: None,
            window_ok,
            warned: false,
            ui_x11: false,
        }
    }

    /// The video overlay runs as an X11 client even on a Wayland session (the bar must be placeable and stay on top).
    pub fn x11(mut self, on: bool) -> Self {
        self.ui_x11 = on;
        self
    }

    pub fn mons(&self) -> &[MonRect] {
        &self.mons
    }

    /// Number of monitors = number of overlay windows.
    pub fn count(&self) -> usize {
        self.mons.len()
    }

    /// Rect, Window or Free, whichever the toolbar currently has.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Selection turned out degenerate or too big: stay in the overlay.
    pub fn reset(&mut self) {
        self.drag = None;
    }
}

/// Window for monitor `i`: borderless, always on top, fullscreen on that monitor (winit's monitor index).
/// The root viewport is `viewport(0)`; the others are immediate viewports with this same builder every pass.
pub fn viewport(i: usize) -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title("SnipFast")
        .with_app_id(crate::APP_ID)
        .with_icon(crate::brand::window_icon())
        .with_decorations(false)
        .with_monitor(i)
        .with_window_level(egui::WindowLevel::AlwaysOnTop)
}

/// The video capture: the same overlay window, but transparent from creation (a window cannot become transparent
/// later), because the root window turns into the rounded recording bar.
pub fn viewport_video(i: usize) -> egui::ViewportBuilder {
    viewport(i).with_transparent(true)
}

/// Does the window's monitor (winit's size in points, times its scale) look like the captured `mon`?
/// Wayland: winit's size is the current mode in hardware px before rotation, divided by the viewport scale;
/// xdg-output's `logical` size is after rotation. So compare in points, either orientation, within
/// max(2 pt, 2%) (rounding at fractional scale). Without a logical size, only the aspect ratio (1%).
/// Elsewhere: both sides within 2 px. An unknown or non-finite size never matches.
pub fn monitor_matches(
    size_pt: Option<egui::Vec2>,
    ppp: f32,
    mon: &MonRect,
    logical: Option<[i32; 2]>,
    wayland: bool,
) -> bool {
    let Some(sz) = size_pt else { return false };
    let (w, h) = (sz.x * ppp, sz.y * ppp);
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 && ppp > 0.0) {
        return false;
    }
    if !wayland {
        return (w - mon.w as f32).abs() <= 2.0 && (h - mon.h as f32).abs() <= 2.0;
    }
    let near = |a: f32, b: f32, tol: f32| (a - b).abs() <= tol;
    match logical {
        Some([lw, lh]) => {
            let (lw, lh) = (lw as f32, lh as f32);
            let ok = |a, b| near(a, lw, (lw * 0.02).max(2.0)) && near(b, lh, (lh * 0.02).max(2.0));
            ok(sz.x, sz.y) || ok(sz.y, sz.x)
        }
        None => {
            let b = mon.w as f32 / mon.h as f32;
            let ok = |a: f32| near(a, b, b * 0.01);
            ok(w / h) || ok(h / w)
        }
    }
}

/// Monitor `i` lies over an earlier monitor (mirrored outputs): it gets no window of its own.
pub fn overlaps_earlier(mons: &[MonRect], i: usize) -> bool {
    let m = mons[i];
    mons[..i]
        .iter()
        .any(|o| m.x < o.x + o.w && o.x < m.x + m.w && m.y < o.y + o.h && o.y < m.y + m.h)
}

/// Frozen pixels are shown on monitor 0 always (a mismatch only warns) and elsewhere only on a match.
fn frozen_shown(i: usize, matches: bool) -> bool {
    i == 0 || matches
}

/// Screen point (egui points, `view` = the overlay's content rect) -> shot image px.
/// The overlay shows the whole monitor stretched over `view`, so this is a plain scale. Works for any ppp.
pub fn to_image_px(p: Pos2, view: Rect, mon: &MonRect) -> [f32; 2] {
    let (sx, sy) = (mon.w as f32 / view.width(), mon.h as f32 / view.height());
    [
        mon.x as f32 + (p.x - view.min.x) * sx,
        mon.y as f32 + (p.y - view.min.y) * sy,
    ]
}

/// Image-px rect -> screen points inside `view` (inverse of `to_image_px`; may extend past `view`).
fn to_view(r: PxRect, view: Rect, mon: &MonRect) -> Rect {
    let (sx, sy) = (view.width() / mon.w as f32, view.height() / mon.h as f32);
    let at = |x: u32, y: u32| {
        egui::pos2(
            view.min.x + (x as f32 - mon.x as f32) * sx,
            view.min.y + (y as f32 - mon.y as f32) * sy,
        )
    };
    Rect::from_min_max(at(r.x, r.y), at(r.x + r.w, r.y + r.h))
}

/// A click in Window mode snips exactly the highlighted rect, nothing else.
fn pick(hover: Option<PxRect>) -> Option<Selection> {
    hover.map(Selection::Rect)
}

/// Undimmed `sel` (screen points, inside `view`) of the frozen image, white border and a size label.
fn paint_clear(
    painter: &egui::Painter,
    tex: egui::TextureId,
    view: Rect,
    sel: Rect,
    label: String,
) {
    let uv = Rect::from_min_max(
        egui::pos2(
            (sel.min.x - view.min.x) / view.width(),
            (sel.min.y - view.min.y) / view.height(),
        ),
        egui::pos2(
            (sel.max.x - view.min.x) / view.width(),
            (sel.max.y - view.min.y) / view.height(),
        ),
    );
    painter.image(tex, sel, uv, Color32::WHITE);
    painter.rect_stroke(
        sel,
        0.0,
        Stroke::new(1.0, Color32::WHITE),
        StrokeKind::Outside,
    );
    let at = if sel.min.y > 28.0 {
        sel.left_top() - egui::vec2(0.0, 24.0)
    } else {
        sel.left_top() + egui::vec2(4.0, 4.0)
    };
    let galley = painter.layout_no_wrap(label, FontId::proportional(13.0), Color32::WHITE);
    painter.rect_filled(
        Rect::from_min_size(at, galley.size()).expand(3.0),
        3.0,
        Color32::from_black_alpha(190),
    );
    painter.galley(at, galley, Color32::WHITE);
}

/// Add a lasso point if it moved at least 1.5 pt (keeps the polygon small); hard cap against runaway drags.
fn push_lasso(pts: &mut Vec<Pos2>, p: Pos2) {
    const MAX_POINTS: usize = 50_000;
    if pts.len() < MAX_POINTS && pts.last().is_none_or(|l| l.distance(p) >= 1.5) {
        pts.push(p);
    }
}

fn finish(d: Drag, view: Rect, mon: &MonRect) -> Option<Selection> {
    match d {
        Drag::Rect { a, b } => {
            rect_from_drag(to_image_px(a, view, mon), to_image_px(b, view, mon), mon)
                .map(Selection::Rect)
        }
        Drag::Free(v) => (v.len() >= 3)
            .then(|| Selection::Free(v.iter().map(|p| to_image_px(*p, view, mon)).collect())),
    }
}

/// Frozen slice of monitor `m` as a texture; downscaled (display only) if one side exceeds the GPU limit.
fn load_slice(ctx: &egui::Context, shot: &Shot, m: &MonRect) -> egui::TextureHandle {
    let limit = tex_limit(ctx.input(|i| i.max_texture_side));
    let (w, h) = shot.image.dimensions();
    let whole = (m.x, m.y, m.w, m.h) == (0, 0, w, h); // single monitor: no crop copy
    let ci = tex_image(&shot.image, (!whole).then_some(*m), limit);
    ctx.load_texture("shot", ci, Default::default())
}

/// One monitor's overlay window (`i` = winit monitor index, `st.count()` > `i`). Called once per window per pass.
/// The toolbar lives on monitor 0 only. A monitor whose size does not match the capture (index > 0) shows
/// only a dark fill: no frozen pixels, no selection, only Esc.
pub fn ui(st: &mut OverlayState, ui: &mut egui::Ui, shot: &Shot, i: usize) -> OverlayResult {
    let ctx = ui.ctx().clone();
    let view = ctx.content_rect();
    let ppp = ctx.pixels_per_point();
    let mon = st.mons[i];
    // Esc closes an open menu first (egui does that); it ends the snip only when no menu is open.
    let esc = ctx.input(|inp| inp.key_pressed(Key::Escape)) && !egui::Popup::is_any_open(&ctx);
    let painter = ctx.layer_painter(egui::LayerId::background());

    let size = ctx.input(|inp| inp.viewport().monitor_size);
    let logical = st.logical.as_ref().and_then(|l| l.get(i).copied());
    let matches = monitor_matches(
        size,
        ppp,
        &mon,
        logical,
        crate::platform::wayland() && !st.ui_x11,
    );
    let bad_long = if matches {
        st.bad_since[i] = None;
        false
    } else {
        st.bad_since[i]
            .get_or_insert_with(std::time::Instant::now)
            .elapsed()
            > std::time::Duration::from_secs(1)
    };
    if bad_long && !st.warned {
        st.warned = true;
        eprintln!(
            "snipfast: a monitor did not match the captured layout or reports no size; it is shown dimmed only"
        );
    }
    if !frozen_shown(i, matches) {
        painter.rect_filled(view, 0.0, Color32::from_gray(24));
        if !st.warned {
            // winit reports the size (and scale) a frame late; keep checking until it matches or we warned.
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        return if esc {
            OverlayResult::Cancel
        } else {
            OverlayResult::None
        };
    }

    let tex = st.tex[i]
        .get_or_insert_with(|| load_slice(&ctx, shot, &mon))
        .clone();

    let full_uv = Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0));
    painter.image(tex.id(), view, full_uv, Color32::WHITE);
    painter.rect_filled(view, 0.0, Color32::from_black_alpha(120));

    let mut result = OverlayResult::None;
    let bg = ui
        .interact(
            view,
            Id::unique(egui::IdSalt::new("overlay_bg")),
            Sense::drag(),
        )
        .on_hover_cursor(CursorIcon::Crosshair);
    let pos = bg.interact_pointer_pos();
    if bg.drag_started() && st.mode != Mode::Window {
        st.drag = pos.map(|p| {
            let d = if st.mode == Mode::Free {
                Drag::Free(vec![p])
            } else {
                Drag::Rect { a: p, b: p }
            };
            (i, d)
        });
    }
    let mine = st.drag.as_ref().is_some_and(|(di, _)| *di == i);
    if bg.dragged()
        && mine
        && let Some(p) = pos
    {
        match &mut st.drag {
            Some((_, Drag::Rect { b, .. })) => *b = p,
            Some((_, Drag::Free(v))) => push_lasso(v, p),
            None => {}
        }
    }
    if bg.drag_stopped()
        && mine
        && let Some((_, d)) = st.drag.take()
        && let Some(sel) = finish(d, view, &mon)
    {
        result = OverlayResult::Done { sel, mon, ppp };
    }
    if st.mode == Mode::Window {
        let wins = shot.windows.as_deref().unwrap_or(&[]);
        if let Some(p) = ctx
            .input(|inp| inp.pointer.hover_pos())
            .filter(|p| view.contains(*p))
        {
            st.hover = window_at(wins, to_image_px(p, view, &mon));
        }
        if bg.drag_stopped()
            && let Some(sel) = pick(st.hover)
        {
            result = OverlayResult::Done { sel, mon, ppp };
        }
        if let Some(h) = st.hover {
            let r = to_view(h, view, &mon).intersect(view);
            if r.width() > 0.0 && r.height() > 0.0 {
                paint_clear(&painter, tex.id(), view, r, format!("{} x {}", h.w, h.h));
            }
        }
    }

    match st.drag.as_ref().filter(|_| mine).map(|(_, d)| d) {
        Some(Drag::Rect { a, b }) => {
            let sel = Rect::from_two_pos(*a, *b).intersect(view);
            if let Some(r) = rect_from_drag(
                to_image_px(*a, view, &mon),
                to_image_px(*b, view, &mon),
                &mon,
            ) {
                paint_clear(&painter, tex.id(), view, sel, format!("{} x {}", r.w, r.h));
            }
        }
        Some(Drag::Free(v)) => {
            painter.add(Shape::closed_line(
                v.clone(),
                Stroke::new(1.5, Color32::WHITE),
            ));
        }
        None => {}
    }

    let (mut full, mut close, mut portal, mut switch) = (false, false, false, None);
    if i == 0 {
        egui::Area::new(Id::unique(egui::IdSalt::new("toolbar")))
            .anchor(Align2::CENTER_TOP, [0.0, 16.0])
            .order(egui::Order::Foreground)
            .show(&ctx, |ui| {
                ui::pill(ui, |ui| {
                    let video = st.mode == Mode::Video;
                    let mut sel = usize::from(video);
                    let video_ok = cfg!(target_os = "linux");
                    if ui::segmented(
                        ui,
                        &[(ui::CAMERA, "Snip", true), (ui::VIDEO, "Record", video_ok)],
                        &mut sel,
                    ) {
                        switch = Some(if sel == 1 { Mode::Video } else { Mode::Rect });
                    }
                    let icon = match st.mode {
                        Mode::Window => ui::WINDOW,
                        Mode::Free => ui::FREE,
                        Mode::Full => ui::FULL,
                        Mode::Rect | Mode::Video => ui::RECT,
                    };
                    ui::dropdown_button(ui, "shape", icon, "Capture mode", |ui| {
                        // Recording: drag an area, or Screen for this (the first) monitor.
                        let (rect_label, full_label) = if video {
                            ("Area", "Screen")
                        } else {
                            ("Rectangle", "Full screen")
                        };
                        if ui::menu_item(
                            ui,
                            Some(ui::RECT),
                            rect_label,
                            st.mode != Mode::Window && st.mode != Mode::Free,
                        )
                        .clicked()
                            && !video
                        {
                            st.mode = Mode::Rect;
                        }
                        if !video {
                            if st.window_ok {
                                let mut r = ui::menu_item(
                                    ui,
                                    Some(ui::WINDOW),
                                    "Window",
                                    st.mode == Mode::Window,
                                );
                                if crate::platform::wayland() {
                                    r = r.on_hover_text(crate::home::WAYLAND_WINDOW_NOTE);
                                }
                                if r.clicked() {
                                    if shot.windows.is_none() {
                                        portal = true; // cannot list windows here: GNOME's picker does it
                                    } else {
                                        st.mode = Mode::Window;
                                    }
                                }
                            }
                            if ui::menu_item(ui, Some(ui::FREE), "Freeform", st.mode == Mode::Free)
                                .clicked()
                            {
                                st.mode = Mode::Free;
                            }
                        }
                        if ui::menu_item(ui, Some(ui::FULL), full_label, false).clicked() {
                            full = true;
                        }
                    });
                    ui::separator(ui);
                    close = ui::icon_button(ui, ui::DISMISS, "Close (Esc)").clicked();
                });
            });
    }

    if close || esc {
        return OverlayResult::Cancel;
    }
    if portal {
        return OverlayResult::WindowPortal;
    }
    if let Some(m) = switch {
        return OverlayResult::Switch(m);
    }
    if full {
        return OverlayResult::Done {
            sel: Selection::Full,
            // Video records one screen: the monitor this toolbar is on (index 0), not the whole desktop.
            mon: if st.mode == Mode::Video {
                mon
            } else {
                full_rect(shot)
            },
            ppp,
        };
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shot::PxRect;
    use egui::pos2;

    // 1920x1080 px monitor at ppp 1.25 -> content rect 1536x864 pt.
    const MON: MonRect = MonRect {
        x: 0,
        y: 0,
        w: 1920,
        h: 1080,
    };
    fn view() -> Rect {
        Rect::from_min_size(Pos2::ZERO, egui::vec2(1536.0, 864.0))
    }

    #[test]
    fn video_window_is_transparent_and_photo_is_not() {
        assert_eq!(viewport_video(0).transparent, Some(true));
        assert_ne!(viewport(0).transparent, Some(true));
    }

    #[test]
    fn x11_ui_on_a_wayland_session_compares_in_x_px() {
        // 1920x1080 X monitor at ppp 1.25: winit reports 1536x864 pt.
        let sz = Some(egui::vec2(1536.0, 864.0));
        assert!(monitor_matches(sz, 1.25, &MON, None, false));
        // The compositor's logical size (1536x864 at scale 1.25) would not match in X px with the Wayland rule when
        // the logical size is something else: the X11 flag selects the px rule.
        assert!(!monitor_matches(sz, 1.25, &MON, Some([1280, 720]), true));
        assert!(
            OverlayState::new(vec![MON], None, Mode::Video, true)
                .x11(true)
                .ui_x11
        );
    }

    #[test]
    fn to_image_px_scales_by_ppp() {
        assert_eq!(
            to_image_px(pos2(100.0, 200.0), view(), &MON),
            [125.0, 250.0]
        );
        assert_eq!(
            to_image_px(pos2(1536.0, 864.0), view(), &MON),
            [1920.0, 1080.0]
        );
    }

    #[test]
    fn to_image_px_adds_monitor_offset() {
        let mon = MonRect {
            x: 1920,
            y: 10,
            w: 1920,
            h: 1080,
        };
        assert_eq!(to_image_px(pos2(0.0, 0.0), view(), &mon), [1920.0, 10.0]);
    }

    #[test]
    fn rect_drag_400x300_pt_is_500x375_px() {
        let d = Drag::Rect {
            a: pos2(500.0, 100.0),
            b: pos2(100.0, 400.0),
        }; // reversed corners
        let Some(Selection::Rect(r)) = finish(d, view(), &MON) else {
            panic!("no rect")
        };
        assert_eq!(
            r,
            PxRect {
                x: 125,
                y: 125,
                w: 500,
                h: 375
            }
        );
    }

    #[test]
    fn tiny_rect_drag_is_ignored() {
        assert!(
            finish(
                Drag::Rect {
                    a: pos2(10.0, 10.0),
                    b: pos2(10.5, 90.0)
                },
                view(),
                &MON
            )
            .is_none()
        );
    }

    #[test]
    fn lasso_points_become_physical_px() {
        let d = Drag::Free(vec![pos2(80.0, 80.0), pos2(160.0, 80.0), pos2(80.0, 160.0)]);
        let Some(Selection::Free(p)) = finish(d, view(), &MON) else {
            panic!("no polygon")
        };
        assert_eq!(p, vec![[100.0, 100.0], [200.0, 100.0], [100.0, 200.0]]);
        assert!(
            finish(
                Drag::Free(vec![pos2(1.0, 1.0), pos2(9.0, 9.0)]),
                view(),
                &MON
            )
            .is_none()
        );
    }

    #[test]
    fn lasso_skips_tiny_moves_and_caps() {
        let mut v = vec![];
        for p in [
            pos2(0.0, 0.0),
            pos2(0.5, 0.5),
            pos2(3.0, 0.0),
            pos2(3.2, 0.1),
        ] {
            push_lasso(&mut v, p);
        }
        assert_eq!(v, vec![pos2(0.0, 0.0), pos2(3.0, 0.0)]);
        let mut big = vec![pos2(0.0, 0.0); 50_000];
        push_lasso(&mut big, pos2(100.0, 100.0));
        assert_eq!(big.len(), 50_000);
    }

    #[test]
    fn monitor_matches_x11_within_2_px() {
        let at = |w: f32, h: f32, ppp: f32| {
            monitor_matches(Some(egui::vec2(w, h)), ppp, &MON, None, false)
        };
        assert!(at(1920.0, 1080.0, 1.0));
        assert!(at(1536.0, 864.0, 1.25));
        assert!(at(1922.0, 1078.0, 1.0), "off by 2 is fine");
        assert!(!at(1923.0, 1080.0, 1.0), "off by 3");
        assert!(!at(1920.0, 1083.0, 1.0));
        assert!(!at(3840.0, 2160.0, 1.0), "another monitor");
    }

    #[test]
    fn monitor_matches_wayland_compares_logical_size() {
        // 1920x1080 px monitor at scale 1.25: logical 1536x864.
        let at = |w: f32, h: f32, l: [i32; 2]| {
            monitor_matches(Some(egui::vec2(w, h)), 1.25, &MON, Some(l), true)
        };
        assert!(at(1536.0, 864.0, [1536, 864]));
        assert!(at(1536.0, 865.0, [1536, 864]), "rounding");
        assert!(at(1536.0, 864.0, [1517, 853]), "within 2%");
        assert!(!at(1536.0, 864.0, [1400, 787]), "8% off");
        // Rotated: winit reports the mode before rotation (1920x1080 / 1.25), xdg-output after (864x1536).
        let portrait = MonRect {
            x: 0,
            y: 0,
            w: 1080,
            h: 1920,
        };
        assert!(monitor_matches(
            Some(egui::vec2(1536.0, 864.0)),
            1.25,
            &portrait,
            Some([864, 1536]),
            true
        ));
        // 16:9 laptop (1536x864 pt) against a 16:9 4K projector at scale 2 (1920x1080 pt): swapped.
        assert!(!at(1536.0, 864.0, [1920, 1080]));
        assert!(!at(1920.0, 1080.0, [1536, 864]));
    }

    #[test]
    fn monitor_matches_wayland_aspect_only_without_logical_size() {
        let at = |w: f32, h: f32, ppp: f32| {
            monitor_matches(Some(egui::vec2(w, h)), ppp, &MON, None, true)
        };
        assert!(at(1536.0, 864.0, 1.25));
        assert!(at(1920.0, 1080.0, 2.0), "scale is not compared");
        assert!(at(1536.0, 865.0, 1.25), "within 1%");
        assert!(at(1080.0, 1920.0, 1.0), "rotated");
        assert!(!at(1920.0, 1200.0, 1.0), "16:10 is not 16:9");
    }

    #[test]
    fn monitor_matches_unknown_or_bad_size_fails_closed() {
        for wayland in [false, true] {
            for l in [None, Some([1920, 1080])] {
                assert!(!monitor_matches(None, 1.0, &MON, l, wayland));
                let bad = [
                    egui::vec2(0.0, 0.0),
                    egui::vec2(f32::NAN, 1080.0),
                    egui::vec2(-1920.0, 1080.0),
                ];
                for sz in bad {
                    assert!(!monitor_matches(Some(sz), 1.0, &MON, l, wayland));
                }
                assert!(!monitor_matches(
                    Some(egui::vec2(1920.0, 1080.0)),
                    0.0,
                    &MON,
                    l,
                    wayland
                ));
            }
        }
    }

    #[test]
    fn overlaps_earlier_finds_mirrors_not_neighbours() {
        let m = |x, y, w, h| MonRect { x, y, w, h };
        let side = [m(0, 0, 1920, 1080), m(1920, 0, 1920, 1080)];
        assert!(!overlaps_earlier(&side, 0));
        assert!(
            !overlaps_earlier(&side, 1),
            "touching edges are not overlap"
        );
        let mirror = [
            m(0, 0, 1920, 1080),
            m(0, 0, 1920, 1080),
            m(1920, 0, 100, 100),
        ];
        assert!(!overlaps_earlier(&mirror, 0));
        assert!(overlaps_earlier(&mirror, 1));
        assert!(!overlaps_earlier(&mirror, 2));
        let partial = [m(0, 0, 1920, 1080), m(1900, 1000, 1920, 1080)];
        assert!(overlaps_earlier(&partial, 1), "a corner overlap counts");
        let first_dup_of_later = [m(0, 0, 10, 10), m(5, 5, 10, 10), m(5, 5, 2, 2)];
        assert!(
            overlaps_earlier(&first_dup_of_later, 2),
            "inside an earlier one"
        );
    }

    #[test]
    fn frozen_pixels_only_on_monitor_0_or_a_match() {
        assert!(frozen_shown(0, false), "monitor 0 only warns");
        assert!(frozen_shown(0, true));
        assert!(frozen_shown(1, true));
        assert!(!frozen_shown(1, false), "i > 0 without a match stays dark");
        assert!(!frozen_shown(2, false));
    }

    #[test]
    fn new_starts_full_as_rect() {
        let st = OverlayState::new(vec![MON, MON], None, Mode::Full, true);
        assert_eq!((st.mode(), st.count()), (Mode::Rect, 2));
        assert_eq!(
            OverlayState::new(vec![MON], None, Mode::Free, true).mode(),
            Mode::Free
        );
        assert_eq!(
            OverlayState::new(vec![MON], None, Mode::Window, true).mode(),
            Mode::Window
        );
        assert_eq!(
            OverlayState::new(vec![MON], None, Mode::Window, false).mode(),
            Mode::Rect
        );
        assert_eq!(
            OverlayState::new(vec![MON], None, Mode::Video, true).mode(),
            Mode::Video
        );
    }

    #[test]
    fn to_view_inverts_to_image_px() {
        let mon = MonRect {
            x: 1920,
            y: 10,
            w: 1920,
            h: 1080,
        };
        let r = PxRect {
            x: 2020,
            y: 110,
            w: 500,
            h: 375,
        };
        let v = to_view(r, view(), &mon);
        assert_eq!((v.min, v.max), (pos2(80.0, 80.0), pos2(480.0, 380.0)));
        let back = to_image_px(v.min, view(), &mon);
        assert_eq!(back, [2020.0, 110.0]);
        // A window that starts left of this monitor extends past the view's left edge.
        let wide = PxRect {
            x: 1820,
            y: 10,
            w: 200,
            h: 100,
        };
        assert!(to_view(wide, view(), &mon).min.x < 0.0);
    }

    #[test]
    fn click_snips_exactly_the_highlighted_rect() {
        let h = PxRect {
            x: 5,
            y: 6,
            w: 70,
            h: 80,
        };
        let Some(Selection::Rect(r)) = pick(Some(h)) else {
            panic!("no rect")
        };
        assert_eq!(r, h);
        assert!(
            pick(None).is_none(),
            "a click outside every window does nothing"
        );
    }
}
