//! Frozen, dimmed overlay: crosshair, floating toolbar, rect / freeform / full selection.
use crate::Mode;
use crate::shot::{MonRect, Selection, Shot, rect_from_drag};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Id, Key, Pos2, Rect, Sense, Shape, Stroke,
    StrokeKind,
};

pub enum OverlayResult {
    None,
    Cancel,
    Done(Selection),
}

enum Drag {
    Rect { a: Pos2, b: Pos2 },
    Free(Vec<Pos2>),
}

pub struct OverlayState {
    tex: Option<egui::TextureHandle>,
    mon: MonRect,
    mode: Mode,
    drag: Option<Drag>,
}

impl OverlayState {
    pub fn new(mon: MonRect, mode: Mode) -> Self {
        // Full never draws a drag, the toolbar button snips at once; start in Rect.
        let mode = if mode == Mode::Full { Mode::Rect } else { mode };
        OverlayState {
            tex: None,
            mon,
            mode,
            drag: None,
        }
    }

    pub fn mon(&self) -> MonRect {
        self.mon
    }

    /// Rect or Free, whichever the toolbar currently has.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Selection turned out degenerate: stay in the overlay.
    pub fn reset(&mut self) {
        self.drag = None;
    }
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

pub fn ui(st: &mut OverlayState, ui: &mut egui::Ui, shot: &Shot) -> OverlayResult {
    let ctx = ui.ctx().clone();
    let view = ctx.content_rect();
    let mon = st.mon;
    let tex = st
        .tex
        .get_or_insert_with(|| {
            // Upload only the monitor slice (keeps textures small once there are several monitors).
            let slice =
                image::imageops::crop_imm(&shot.image, mon.x, mon.y, mon.w, mon.h).to_image();
            let ci = egui::ColorImage::from_rgba_unmultiplied(
                [slice.width() as _, slice.height() as _],
                slice.as_raw(),
            );
            ctx.load_texture("shot", ci, Default::default())
        })
        .clone();

    let painter = ctx.layer_painter(egui::LayerId::background());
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
    if bg.drag_started() {
        st.drag = pos.map(|p| {
            if st.mode == Mode::Free {
                Drag::Free(vec![p])
            } else {
                Drag::Rect { a: p, b: p }
            }
        });
    }
    if bg.dragged()
        && let Some(p) = pos
    {
        match &mut st.drag {
            Some(Drag::Rect { b, .. }) => *b = p,
            Some(Drag::Free(v)) => push_lasso(v, p),
            None => {}
        }
    }
    if bg.drag_stopped()
        && let Some(d) = st.drag.take()
        && let Some(sel) = finish(d, view, &mon)
    {
        result = OverlayResult::Done(sel);
    }

    match &st.drag {
        Some(Drag::Rect { a, b }) => {
            let sel = Rect::from_two_pos(*a, *b).intersect(view);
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
            painter.image(tex.id(), sel, uv, Color32::WHITE); // undimmed
            painter.rect_stroke(
                sel,
                0.0,
                Stroke::new(1.0, Color32::WHITE),
                StrokeKind::Outside,
            );
            if let Some(r) = rect_from_drag(
                to_image_px(*a, view, &mon),
                to_image_px(*b, view, &mon),
                &mon,
            ) {
                let at = if sel.min.y > 28.0 {
                    sel.left_top() - egui::vec2(0.0, 24.0)
                } else {
                    sel.left_top() + egui::vec2(4.0, 4.0)
                };
                let galley = painter.layout_no_wrap(
                    format!("{} x {}", r.w, r.h),
                    FontId::proportional(13.0),
                    Color32::WHITE,
                );
                painter.rect_filled(
                    Rect::from_min_size(at, galley.size()).expand(3.0),
                    3.0,
                    Color32::from_black_alpha(190),
                );
                painter.galley(at, galley, Color32::WHITE);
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

    let (mut full, mut close) = (false, false);
    egui::Area::new(Id::unique(egui::IdSalt::new("toolbar")))
        .anchor(Align2::CENTER_TOP, [0.0, 16.0])
        .order(egui::Order::Foreground)
        .show(&ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut st.mode, Mode::Rect, "Rect");
                    ui.selectable_value(&mut st.mode, Mode::Free, "Free");
                    full = ui.button("Full").clicked();
                    ui.separator();
                    close = ui.button("Close").clicked();
                });
            });
        });

    if close || ctx.input(|i| i.key_pressed(Key::Escape)) {
        return OverlayResult::Cancel;
    }
    if full {
        return OverlayResult::Done(Selection::Full);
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
}
