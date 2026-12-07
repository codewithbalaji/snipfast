//! The floating recording bar (Linux and Windows): where it goes, how big its window is, the dashed border around the recorded
//! area, and the few widgets the states share. The geometry is pure so it can be tested. The video process is an X11
//! client (also under XWayland), because only an X11 window can be placed, kept on top and made click-through on GNOME.
use crate::record::{Audio, bar_place};
use crate::shot::{MonRect, PxRect};
use crate::ui;
use eframe::egui::{
    self, Color32, Context, Margin, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2,
    ViewportCommand as VC, pos2, vec2,
};
use std::time::Duration;

/// Distance of a full-screen pill from the monitor's top-right corner, in X px.
const EDGE: u32 = 16;
/// The dashed border: 2 px thick, then a 2 px clear gap before the recorded pixels (the crop stays clean).
const BORDER: i64 = 2;
const BORDER_GAP: i64 = 2;
const DASH: f32 = 8.0;
/// A window manager that clamps the size must not keep us re-sending it for ever.
const RESIZE_TRIES: u8 = 5;
/// `tooltip_delay` for the bar's window (seconds, about 11 days): a tooltip is drawn inside the bar-sized window, so it
/// would cover the bar's own buttons. The widgets keep their accessibility labels.
pub const NO_TIPS: f32 = 1.0e6;

/// Record red (Fluent "danger").
pub const RED: Color32 = Color32::from_rgb(232, 17, 35);

/// The recorded area in capture px (`rect` on `mon`) and in X px (`x_rect` on `x_mon`), which is where windows go.
/// They are the same on an X11 session and on XWayland with native scaling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geo {
    pub rect: PxRect,
    pub mon: MonRect,
    pub x_rect: PxRect,
    pub x_mon: MonRect,
    /// The whole monitor: nothing lies outside the crop, so no border, and the bar is a pill that is in the video.
    pub full: bool,
    /// Desktop position of the image's top-left corner: windows are placed at `at(origin, x, y, ppp)`. (0, 0) on Linux,
    /// where the X px are already desktop px; on Windows the stitched image can start left of or above the primary.
    pub origin: (i32, i32),
}

impl Geo {
    /// `x_mon`: the same monitor as the X server sees it (RandR); None = the same as `mon`.
    pub fn new(rect: PxRect, mon: MonRect, x_mon: Option<MonRect>) -> Self {
        let x_mon = x_mon.unwrap_or(mon);
        Geo {
            rect,
            mon,
            x_rect: to_x(rect, mon, x_mon),
            x_mon,
            full: covers(rect, mon),
            origin: (0, 0),
        }
    }

    /// `mons` = the overlay's monitors (capture px, winit order). On Linux their RandR twins are used only when the
    /// counts agree. `origin`: the desktop position of the image's top-left corner (`Shot::origin`).
    pub fn for_overlay(rect: PxRect, mon: MonRect, mons: &[MonRect], origin: (i32, i32)) -> Self {
        #[cfg(target_os = "linux")]
        let x_mon = {
            let x = crate::platform::x11_monitors()
                .ok()
                .filter(|v| v.len() == mons.len());
            let i = mons.iter().position(|m| *m == mon);
            x.zip(i).and_then(|(v, i)| v.get(i).copied())
        };
        // Windows: capture px are the window px, so there is no second view of the monitor.
        #[cfg(not(target_os = "linux"))]
        let x_mon = {
            let _ = mons;
            None
        };
        Geo {
            origin,
            ..Self::new(rect, mon, x_mon)
        }
    }
}

fn covers(r: PxRect, m: MonRect) -> bool {
    let u = u64::from;
    u(r.x) <= u(m.x)
        && u(r.y) <= u(m.y)
        && u(r.x) + u(r.w) >= u(m.x) + u(m.w)
        && u(r.y) + u(r.h) >= u(m.y) + u(m.h)
}

/// `r` (inside `mon`) mapped to the X server's view of that monitor: a plain scale, rounded.
fn to_x(r: PxRect, mon: MonRect, x: MonRect) -> PxRect {
    if mon.w == 0 || mon.h == 0 {
        return r;
    }
    let (sx, sy) = (
        f64::from(x.w) / f64::from(mon.w),
        f64::from(x.h) / f64::from(mon.h),
    );
    let at =
        |v: u32, o: u32, xo: u32, s: f64| xo + (f64::from(v.saturating_sub(o)) * s).round() as u32;
    let len = |v: u32, s: f64| ((f64::from(v) * s).round() as u32).max(1);
    PxRect {
        x: at(r.x, mon.x, x.x, sx),
        y: at(r.y, mon.y, x.y, sy),
        w: len(r.w, sx),
        h: len(r.h, sy),
    }
}

/// A point of the window layout (image px) as the logical position a window is asked for: add the desktop origin,
/// divide by the pixels-per-point.
fn at(origin: (i32, i32), x: u32, y: u32, ppp: f32) -> Pos2 {
    let ppp = f64::from(ppp);
    let v = |p: u32, o: i32| (f64::from(p) + f64::from(o)) / ppp;
    pos2(v(x, origin.0) as f32, v(y, origin.1) as f32)
}

/// Top-left of the bar window in X px and whether it ends up in the video. A pill for a whole monitor sits in that
/// monitor's top-right corner (in the video, nothing else is possible); otherwise `bar_place` puts it next to the area.
pub fn bar_pos(g: &Geo, size: (u32, u32)) -> (u32, u32, bool) {
    if !g.full {
        return bar_place(g.x_rect, g.x_mon, size);
    }
    let m = g.x_mon;
    let right = u64::from(m.x) + u64::from(m.w);
    let x = right
        .saturating_sub(u64::from(size.0) + u64::from(EDGE))
        .max(u64::from(m.x));
    let y = (u64::from(m.y) + u64::from(EDGE))
        .min((u64::from(m.y) + u64::from(m.h)).saturating_sub(u64::from(size.1)));
    let px = |v: u64| u32::try_from(v).unwrap_or(u32::MAX);
    (px(x), px(y.max(u64::from(m.y))), true)
}

/// The four strips of the dashed border around `r`, in X px: outside the area by `BORDER_GAP`, clipped to the monitor
/// (a side that would lie off the screen is dropped). Empty for a whole monitor.
pub fn border_strips(g: &Geo) -> Vec<PxRect> {
    if g.full {
        return Vec::new();
    }
    let (m, r) = (g.x_mon, g.x_rect);
    let grow = BORDER + BORDER_GAP;
    let (ox, oy) = (i64::from(r.x) - grow, i64::from(r.y) - grow);
    let (ow, oh) = (i64::from(r.w) + 2 * grow, i64::from(r.h) + 2 * grow);
    let (mx, my) = (i64::from(m.x), i64::from(m.y));
    let (mr, mb) = (mx + i64::from(m.w), my + i64::from(m.h));
    [
        (ox, oy, ow, BORDER),
        (ox, oy + oh - BORDER, ow, BORDER),
        (ox, oy + BORDER, BORDER, oh - 2 * BORDER),
        (ox + ow - BORDER, oy + BORDER, BORDER, oh - 2 * BORDER),
    ]
    .into_iter()
    .filter_map(|(x, y, w, h)| {
        let (x0, y0, x1, y1) = (x.max(mx), y.max(my), (x + w).min(mr), (y + h).min(mb));
        let px = |v: i64| u32::try_from(v).ok();
        (x1 > x0 && y1 > y0).then(|| {
            Some(PxRect {
                x: px(x0)?,
                y: px(y0)?,
                w: px(x1 - x0)?,
                h: px(y1 - y0)?,
            })
        })?
    })
    .collect()
}

/// What the dim label next to Start says: the size, and that the bar will be in the video when it has to be.
pub fn armed_hint(g: &Geo, in_video: bool) -> String {
    let what = if g.full {
        "Screen".to_string()
    } else {
        format!("{} x {}", g.rect.w, g.rect.h)
    };
    if in_video {
        format!("{what} · the bar is in the video")
    } else {
        what
    }
}

/// (size the window should have, whether the measured size changed, whether to send it now). Nothing is sent while the
/// window is still fullscreen (the morph is not done) or once `RESIZE_TRIES` sends did not make it match.
fn settle(
    want: Option<Vec2>,
    measured: Vec2,
    actual: Option<Vec2>,
    tries: u8,
    fullscreen: bool,
) -> (Vec2, bool, bool) {
    let differs = |a: Vec2, b: Vec2, tol: f32| (a.x - b.x).abs() > tol || (a.y - b.y).abs() > tol;
    let changed = want.is_none_or(|w| differs(w, measured, 0.5));
    let target = if changed {
        measured
    } else {
        want.unwrap_or(measured)
    };
    let off = actual.is_none_or(|a| differs(a, target, 1.0)) && (changed || tries < RESIZE_TRIES);
    (target, changed, !fullscreen && off)
}

/// The bar window's size and position bookkeeping. The window is sized to what the bar draws, so the content decides.
#[derive(Default)]
pub struct Win {
    want: Option<Vec2>,
    tries: u8,
    /// The user dragged it: it keeps its place when the size changes.
    moved: bool,
    /// The last placement put the bar inside the recorded area.
    pub in_video: bool,
    /// "Always on top" was sent once the window was out of fullscreen (some window managers lose it otherwise).
    level: bool,
}

impl Win {
    /// The user grabbed the bar: the window manager moves it from here, and it keeps its place when it resizes.
    pub fn drag(&mut self, ctx: &Context) {
        self.moved = true;
        ctx.send_viewport_cmd(VC::StartDrag);
    }

    fn track(&mut self, ctx: &Context, measured: Vec2, g: &Geo) {
        let (full, actual) = ctx.input(|i| {
            let v = i.viewport();
            (v.fullscreen == Some(true), v.inner_rect.map(|r| r.size()))
        });
        let (target, changed, send) = settle(self.want, measured, actual, self.tries, full);
        self.want = Some(target);
        if changed {
            self.tries = 0;
        }
        if !send {
            return;
        }
        self.tries += 1;
        if !self.level {
            self.level = true;
            ctx.send_viewport_cmd(VC::WindowLevel(egui::WindowLevel::AlwaysOnTop));
        }
        ctx.send_viewport_cmd(VC::InnerSize(target));
        let ppp = ctx.pixels_per_point();
        let px = |v: f32| (v * ppp).round() as u32;
        let (x, y, in_video) = bar_pos(g, (px(target.x), px(target.y)));
        self.in_video = in_video;
        if !self.moved {
            ctx.send_viewport_cmd(VC::OuterPosition(at(g.origin, x, y, ppp)));
        }
        ctx.request_repaint_after(Duration::from_millis(50));
    }
}

/// Draws the bar (a rounded flyout-coloured pill, the rest of the window is transparent) and keeps the window sized
/// to it. Dragging the pill moves the window. `add` fills one row.
pub fn bar(ui: &mut Ui, win: &mut Win, g: &Geo, add: impl FnOnce(&mut Ui)) {
    let ctx = ui.ctx().clone();
    let rect = egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(ui, |ui| {
            let p = ui::pal(ui.visuals());
            egui::Frame::new()
                .fill(p.flyout)
                .stroke(Stroke::new(1.0, p.flyout_border))
                .corner_radius(ui::PILL_RADIUS)
                .inner_margin(Margin::same(6))
                .show(ui, |ui| ui.horizontal(add))
                .response
                .rect
        })
        .inner;
    // A press on the bar that no button took: move the window. (A drag-sensing widget behind the buttons would
    // swallow their clicks, so this looks at the press itself.)
    let on_bar = ctx.input(|i| {
        i.pointer.primary_pressed() && i.pointer.interact_pos().is_some_and(|p| rect.contains(p))
    });
    if on_bar && !ctx.egui_is_using_pointer() {
        win.drag(&ctx);
    }
    win.track(&ctx, rect.size(), g);
}

/// A red recording dot; `on` false draws it faint (the blink).
pub fn dot(ui: &mut Ui, on: bool) {
    let (r, _) = ui.allocate_exact_size(vec2(14.0, CTRL), Sense::hover());
    let c = if on { RED } else { RED.gamma_multiply(0.3) };
    ui.painter().circle_filled(r.center(), 5.0, c);
}

const CTRL: f32 = ui::CTRL_H;

/// `00:12` in a steady-width font, so the window does not change size every second.
pub fn time(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).monospace().size(14.0));
}

/// An on/off icon button: the plain "off" icon, or the accent-coloured "on" icon. True when clicked.
pub fn toggle(ui: &mut Ui, on: &mut bool, ic: (ui::Icon, ui::Icon), tip: (&str, &str)) -> bool {
    let r = if *on {
        ui::icon_button_filled(ui, ic.0, ui::pal(ui.visuals()).accent, tip.0)
    } else {
        ui::icon_button(ui, ic.1, tip.1)
    };
    let clicked = r.clicked();
    if clicked {
        *on = !*on;
    }
    clicked
}

/// A read-only mic or speaker icon (the choice is locked while recording): dim when on, fainter when off.
pub fn state_icon(ui: &mut Ui, on: bool, ic: (ui::Icon, ui::Icon), tip: &str) {
    let p = ui::pal(ui.visuals());
    let (icon, col) = if on {
        (ic.0, p.text_dim)
    } else {
        (ic.1, p.text_disabled)
    };
    // No hover tooltip (see `NO_TIPS`); the label is for screen readers.
    ui.label(RichText::new(icon.ch).font(ui::font(icon, 18.0)).color(col))
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, tip));
}

pub const MIC: (ui::Icon, ui::Icon) = (ui::MIC, ui::MIC_OFF);
pub const SPEAKER: (ui::Icon, ui::Icon) = (ui::SPEAKER, ui::SPEAKER_OFF);

/// The mic and speaker states for the bar while recording (`only_on`: the collapsed pill shows only what is on).
pub fn audio_icons(ui: &mut Ui, a: Audio, only_on: bool) {
    if a.mic || !only_on {
        state_icon(
            ui,
            a.mic,
            MIC,
            if a.mic {
                "Microphone is recording"
            } else {
                "Microphone is off"
            },
        );
    }
    if a.sys || !only_on {
        state_icon(
            ui,
            a.sys,
            SPEAKER,
            if a.sys {
                "System sound is recording"
            } else {
                "System sound is off"
            },
        );
    }
}

/// The four border strips as click-through, always-on-top, unmanaged X11 windows (override-redirect: exact place, no
/// focus, no Alt+Tab entry). Called every pass while the border should show; egui closes a viewport not shown.
pub fn show_border(ctx: &Context, strips: &[PxRect], origin: (i32, i32)) {
    let ppp = ctx.pixels_per_point();
    for (i, s) in strips.iter().enumerate() {
        let (pos, size): (Pos2, Vec2) = (
            at(origin, s.x, s.y, ppp),
            vec2(s.w as f32 / ppp, s.h as f32 / ppp),
        );
        // Windows finds the strip's window by this title, with this process's id so another SnipFast is never matched
        // (see below); Linux keeps the plain one.
        let title = if cfg!(windows) {
            format!("SnipFast border {i} {}", std::process::id())
        } else {
            "SnipFast".to_string()
        };
        let vb = egui::ViewportBuilder::default()
            .with_title(title.clone())
            .with_app_id(crate::APP_ID)
            .with_decorations(false)
            .with_resizable(false)
            .with_taskbar(false)
            .with_active(false)
            .with_override_redirect(true)
            .with_mouse_passthrough(true)
            .with_window_level(egui::WindowLevel::AlwaysOnTop)
            .with_position(pos)
            .with_inner_size(size);
        let id = egui::ViewportId::from_hash_of(("snip-border", i));
        ctx.show_viewport_immediate(id, vb, |ui, _| {
            // Mixed scaling (Windows): the builder's logical values are converted with the scale of the monitor the
            // window is created on. Place it again in its own pixels-per-point, so a strip is never inside the video.
            // Only sent when it is off by more than 1 px: with one scale (Linux) nothing is sent.
            let c = ui.ctx();
            let ppp = c.pixels_per_point();
            let (pos, size) = (
                at(origin, s.x, s.y, ppp),
                vec2(s.w as f32 / ppp, s.h as f32 / ppp),
            );
            let (now_pos, now_size) = c.input(|i| {
                let v = i.viewport();
                (v.outer_rect.map(|r| r.min), v.inner_rect.map(|r| r.size()))
            });
            if now_pos.is_none_or(|p| (p - pos).length() * ppp > 1.0) {
                c.send_viewport_cmd(VC::OuterPosition(pos));
            }
            if now_size.is_none_or(|z| (z - size).length() * ppp > 1.0) {
                c.send_viewport_cmd(VC::InnerSize(size));
            }
            // Windows 11 draws a shadow and rounded outline around these thin windows, and they would show in the
            // video at the edge of the area: keep them out of captures (once, when the window exists).
            #[cfg(windows)]
            {
                let key = egui::Id::unique(("snip-border-hidden", i));
                if !c.data(|d| d.get_temp::<bool>(key).unwrap_or(false))
                    && crate::platform::hide_by_title(&title)
                {
                    c.data_mut(|d| d.insert_temp(key, true));
                }
            }
            dashes(ui);
        });
    }
}

/// White and dark dashes along the window's long side: visible on any background.
fn dashes(ui: &Ui) {
    let ctx = ui.ctx();
    let r = ctx.content_rect();
    let p = ctx.layer_painter(egui::LayerId::background());
    let horizontal = r.width() >= r.height();
    let len = if horizontal { r.width() } else { r.height() };
    let (mut t, mut n) = (0.0_f32, 0_u32);
    while t < len {
        let end = (t + DASH).min(len);
        let seg = if horizontal {
            Rect::from_min_max(pos2(r.min.x + t, r.min.y), pos2(r.min.x + end, r.max.y))
        } else {
            Rect::from_min_max(pos2(r.min.x, r.min.y + t), pos2(r.max.x, r.min.y + end))
        };
        let c = if n % 2 == 0 {
            Color32::WHITE
        } else {
            Color32::from_gray(24)
        };
        p.rect_filled(seg, 0.0, c);
        (t, n) = (end, n + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: u32, y: u32, w: u32, h: u32) -> PxRect {
        PxRect { x, y, w, h }
    }
    fn m(x: u32, y: u32, w: u32, h: u32) -> MonRect {
        MonRect { x, y, w, h }
    }

    #[test]
    fn geo_full_and_scaled() {
        let mon = m(0, 0, 1920, 1080);
        let g = Geo::new(r(0, 0, 1920, 1080), mon, None);
        assert!(g.full);
        assert!(!Geo::new(r(0, 0, 1920, 1079), mon, None).full);
        assert_eq!(
            Geo::new(r(10, 20, 30, 40), mon, None).x_rect,
            r(10, 20, 30, 40)
        );
        // The X server sees the same monitor at 1280 wide, shifted: a proportional map.
        let g = Geo::new(r(960, 540, 480, 270), mon, Some(m(100, 50, 1280, 720)));
        assert_eq!(g.x_rect, r(740, 410, 320, 180));
        assert!(!g.full);
        // Second monitor: offsets are relative to it.
        let g = Geo::new(
            r(2020, 10, 100, 100),
            m(1920, 0, 1920, 1080),
            Some(m(1920, 0, 1920, 1080)),
        );
        assert_eq!(g.x_rect, r(2020, 10, 100, 100));
        // A zero monitor does not divide by zero.
        assert_eq!(to_x(r(1, 2, 3, 4), m(0, 0, 0, 0), mon), r(1, 2, 3, 4));
    }

    #[test]
    fn bar_goes_next_to_the_area_or_into_the_corner_for_a_screen() {
        let mon = m(0, 0, 1920, 1080);
        let area = Geo::new(r(800, 400, 400, 300), mon, None);
        assert_eq!(bar_pos(&area, (300, 48)), (850, 344, false));
        let full = Geo::new(r(0, 0, 1920, 1080), mon, None);
        assert_eq!(bar_pos(&full, (100, 40)), (1804, 16, true));
        // Second monitor, and a pill wider than the monitor.
        let g = Geo::new(r(2000, 0, 1280, 720), m(2000, 0, 1280, 720), None);
        assert_eq!(bar_pos(&g, (100, 40)), (3164, 16, true));
        assert_eq!(bar_pos(&g, (5000, 40)), (2000, 16, true));
        assert_eq!(bar_pos(&g, (100, 5000)), (3164, 0, true));
    }

    #[test]
    fn border_lies_outside_the_crop_and_inside_the_monitor() {
        let mon = m(0, 0, 1920, 1080);
        let g = Geo::new(r(100, 100, 400, 300), mon, None);
        let s = border_strips(&g);
        assert_eq!(s.len(), 4);
        let area = (100u32, 100u32, 500u32, 400u32); // x, y, right, bottom
        for t in &s {
            let overlaps = t.x < area.2 && t.x + t.w > area.0 && t.y < area.3 && t.y + t.h > area.1;
            assert!(!overlaps, "{t:?} overlaps the area");
            // at least the 2 px gap between the border and the area on every side
            let gap = |a: i64| a >= 2;
            let (tr, tb) = (i64::from(t.x + t.w), i64::from(t.y + t.h));
            let near = [
                i64::from(area.0) - tr,
                i64::from(t.x) - i64::from(area.2),
                i64::from(area.1) - tb,
                i64::from(t.y) - i64::from(area.3),
            ];
            assert!(near.iter().any(|d| gap(*d)), "{t:?} is closer than 2 px");
        }
        // Top edge strip: 2 px high, 4 px above the area, spanning the grown width.
        assert_eq!(s[0], r(96, 96, 408, 2));
        // At the top-left corner of the monitor the sides that would lie off screen are dropped.
        let g = Geo::new(r(0, 0, 400, 300), mon, None);
        let s = border_strips(&g);
        assert_eq!(s.len(), 2, "{s:?}");
        assert!(s.iter().all(|t| t.x + t.w <= 1920 && t.y + t.h <= 1080));
        // A whole monitor has none.
        assert!(border_strips(&Geo::new(r(0, 0, 1920, 1080), mon, None)).is_empty());
        // Near the right and bottom edge: clipped to the monitor.
        let g = Geo::new(r(1500, 700, 420, 380), mon, None);
        assert!(
            border_strips(&g)
                .iter()
                .all(|t| t.x + t.w <= 1920 && t.y + t.h <= 1080)
        );
    }

    #[test]
    fn at_adds_the_origin() {
        // A monitor left of the primary: the image starts at desktop x = -1920.
        assert_eq!(at((-1920, 0), 2020, 10, 1.25), pos2(80.0, 8.0));
        assert_eq!(at((0, 0), 100, 50, 1.0), pos2(100.0, 50.0));
        assert_eq!(at((5, -7), 0, 7, 1.0), pos2(5.0, 0.0));
        assert_eq!(
            Geo::new(r(0, 0, 10, 10), m(0, 0, 10, 10), None).origin,
            (0, 0)
        );
    }

    #[test]
    fn hint_says_when_the_bar_is_in_the_video() {
        let mon = m(0, 0, 1920, 1080);
        let a = Geo::new(r(0, 0, 640, 360), mon, None);
        assert_eq!(armed_hint(&a, false), "640 x 360");
        assert_eq!(armed_hint(&a, true), "640 x 360 · the bar is in the video");
        let f = Geo::new(r(0, 0, 1920, 1080), mon, None);
        assert_eq!(armed_hint(&f, true), "Screen · the bar is in the video");
    }

    #[test]
    fn window_follows_content_and_gives_up_after_a_few_tries() {
        let v = |x, y| vec2(x, y);
        // First frame: nothing known yet, so send.
        assert_eq!(
            settle(None, v(300.0, 46.0), None, 0, false),
            (v(300.0, 46.0), true, true)
        );
        // Same size, window already that size: nothing to do.
        assert_eq!(
            settle(
                Some(v(300.0, 46.0)),
                v(300.2, 46.0),
                Some(v(300.0, 46.0)),
                1,
                false
            ),
            (v(300.0, 46.0), false, false)
        );
        // Content grew: send the new size.
        assert_eq!(
            settle(
                Some(v(300.0, 46.0)),
                v(420.0, 90.0),
                Some(v(300.0, 46.0)),
                1,
                false
            ),
            (v(420.0, 90.0), true, true)
        );
        // The window ignored it: retry up to the limit, then stop.
        let w = Some(v(300.0, 46.0));
        assert!(
            settle(
                w,
                v(300.0, 46.0),
                Some(v(900.0, 700.0)),
                RESIZE_TRIES - 1,
                false
            )
            .2
        );
        assert!(
            !settle(
                w,
                v(300.0, 46.0),
                Some(v(900.0, 700.0)),
                RESIZE_TRIES,
                false
            )
            .2
        );
        // Still fullscreen (the morph is not done): never send.
        assert!(!settle(None, v(300.0, 46.0), Some(v(1920.0, 1080.0)), 0, true).2);
        // No size reported: send (until the limit).
        assert!(settle(w, v(300.0, 46.0), None, 2, false).2);
    }
}
