//! Toolbar widgets. Each one is focusable (Tab, Space/Enter), has a tooltip that also shows while disabled, and
//! exposes its label to accessibility.
use super::{
    BAR_H, CHEVRON, CHEVRON_SIZE, CTRL_H, GAP, ICON_SIZE, Icon, PAD_X, PILL_RADIUS, Palette,
    RADIUS, icon, pal,
};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Frame, Margin, Popup, Rect, Response, Role, Sense,
    Stroke, StrokeKind, Ui, Visuals, WidgetInfo, pos2, vec2,
};
use std::hash::Hash;

const ICON_BTN_W: f32 = 38.0;
const SEG_W: f32 = 38.0;
const TOOL: f32 = 36.0;
const MENU_W: f32 = 176.0;
const BODY: f32 = 14.0;
const SWITCH_W: f32 = 40.0;
const SWITCH_H: f32 = 20.0;

pub fn bar_frame(v: &Visuals) -> Frame {
    Frame::new()
        .fill(pal(v).bar)
        .inner_margin(Margin::symmetric(
            PAD_X as i8,
            ((BAR_H - CTRL_H) / 2.0) as i8,
        ))
}
pub fn home_frame(v: &Visuals) -> Frame {
    Frame::new().fill(pal(v).home)
}
pub fn canvas_frame(v: &Visuals) -> Frame {
    Frame::new().fill(pal(v).canvas)
}

fn describe(r: &Response, role: Role, enabled: bool, label: &str, selected: Option<bool>) {
    r.widget_info(|| {
        let mut i = WidgetInfo::labeled(role, enabled, label);
        i.selected = selected;
        i
    });
}

/// Tooltip text on enabled and disabled controls.
fn tip(r: Response, text: &str) -> Response {
    r.on_hover_text(text).on_disabled_hover_text(text)
}

fn state_fill(ui: &Ui, r: &Response, p: &Palette, open: bool, corner: u8) {
    if !ui.is_enabled() {
        return;
    }
    let fill = if r.is_pointer_button_down_on() || open {
        p.pressed
    } else if r.hovered() {
        p.hover
    } else {
        return;
    };
    ui.painter().rect_filled(r.rect, corner, fill);
}

fn focus_ring(ui: &Ui, r: &Response, p: &Palette) {
    if r.has_focus() {
        ui.painter().rect_stroke(
            r.rect.expand(1.0),
            CornerRadius::same(6),
            Stroke::new(2.0, p.text),
            StrokeKind::Outside,
        );
    }
}

fn fg(ui: &Ui, p: &Palette) -> Color32 {
    if ui.is_enabled() {
        p.text
    } else {
        p.text_disabled
    }
}

/// Subtle (frameless) 38x32 icon button.
pub fn icon_button(ui: &mut Ui, ic: Icon, tooltip: &str) -> Response {
    icon_button_impl(ui, ic, None, tooltip)
}

/// The same size, but with the filled, bordered look of `icon_text_button` and a coloured icon (the editor's New).
pub fn icon_button_filled(ui: &mut Ui, ic: Icon, icon_color: Color32, tooltip: &str) -> Response {
    icon_button_impl(ui, ic, Some(icon_color), tooltip)
}

fn icon_button_impl(ui: &mut Ui, ic: Icon, filled: Option<Color32>, tooltip: &str) -> Response {
    let p = pal(ui.visuals());
    let enabled = ui.is_enabled();
    let r = ui.allocate_response(vec2(ICON_BTN_W, CTRL_H), Sense::click());
    describe(&r, Role::Button, enabled, tooltip, None);
    if filled.is_some() {
        ui.painter().rect_filled(r.rect, RADIUS, p.btn);
        ui.painter().rect_stroke(
            r.rect,
            RADIUS,
            Stroke::new(1.0, p.btn_border),
            StrokeKind::Inside,
        );
    }
    state_fill(ui, &r, p, false, RADIUS);
    let col = match filled {
        Some(c) if enabled => c,
        _ => fg(ui, p),
    };
    icon::paint(ui.painter(), r.rect.center(), ic, ICON_SIZE, col);
    focus_ring(ui, &r, p);
    tip(r, tooltip)
}

/// Filled button with a border: an icon (optionally coloured) and a label. At least 75 wide.
pub fn icon_text_button(
    ui: &mut Ui,
    ic: Icon,
    icon_color: Option<Color32>,
    text: &str,
    tooltip: &str,
) -> Response {
    icon_text_button_with(
        ui,
        |p, c, col| icon::paint(p, c, ic, ICON_SIZE, col),
        icon_color,
        text,
        tooltip,
    )
}

/// `icon_text_button` with a drawn icon (`paint(painter, centre, colour)`, within 16x16) for glyphs the font lacks.
pub fn icon_text_button_with(
    ui: &mut Ui,
    paint_icon: impl FnOnce(&egui::Painter, egui::Pos2, Color32),
    icon_color: Option<Color32>,
    text: &str,
    tooltip: &str,
) -> Response {
    let p = pal(ui.visuals());
    let enabled = ui.is_enabled();
    let col = fg(ui, p);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(BODY), col);
    let content_w = 16.0 + 8.0 + galley.size().x;
    let r = ui.allocate_response(vec2((content_w + 24.0).max(75.0), CTRL_H), Sense::click());
    describe(&r, Role::Button, enabled, text, None);
    let painter = ui.painter();
    painter.rect_filled(r.rect, RADIUS, p.btn);
    painter.rect_stroke(
        r.rect,
        RADIUS,
        Stroke::new(1.0, p.btn_border),
        StrokeKind::Inside,
    );
    state_fill(ui, &r, p, false, RADIUS);
    let x = r.rect.center().x - content_w / 2.0;
    let cy = r.rect.center().y;
    let ic_col = if enabled {
        icon_color.unwrap_or(p.text)
    } else {
        p.text_disabled
    };
    paint_icon(ui.painter(), pos2(x + 8.0, cy), ic_col);
    ui.painter()
        .galley(pos2(x + 24.0, cy - galley.size().y / 2.0), galley, col);
    focus_ring(ui, &r, p);
    tip(r, tooltip)
}

/// A group of exclusive toggles (`items`: icon, tooltip, enabled). True when the selection changed.
pub fn segmented(ui: &mut Ui, items: &[(Icon, &str, bool)], selected: &mut usize) -> bool {
    let p = pal(ui.visuals());
    let group_enabled = ui.is_enabled();
    let (rect, group) = ui.allocate_exact_size(
        vec2(SEG_W * items.len() as f32 + 1.0, CTRL_H),
        Sense::hover(),
    );
    ui.painter().rect_filled(rect, RADIUS, p.seg);
    ui.painter().rect_stroke(
        rect,
        RADIUS,
        Stroke::new(1.0, p.seg_border),
        StrokeKind::Inside,
    );
    let mut changed = false;
    for (i, (ic, tooltip, enabled)) in items.iter().enumerate() {
        let on = *enabled && group_enabled;
        let seg = Rect::from_min_size(
            rect.min + vec2(0.5 + SEG_W * i as f32, 0.0),
            vec2(SEG_W, CTRL_H),
        );
        let sense = if on { Sense::click() } else { Sense::hover() };
        let r = ui.interact(seg, group.id.with(i), sense);
        let sel = *selected == i;
        describe(&r, Role::RadioButton, on, tooltip, Some(sel));
        let inner = seg; // the reference selected segment fills its cell
        if sel {
            ui.painter().rect_filled(inner, RADIUS, p.seg_sel);
            ui.painter().rect_stroke(
                inner,
                RADIUS,
                Stroke::new(1.0, p.seg_sel_border),
                StrokeKind::Inside,
            );
        } else if on && (r.is_pointer_button_down_on() || r.hovered()) {
            ui.painter().rect_filled(
                inner,
                RADIUS,
                if r.is_pointer_button_down_on() {
                    p.pressed
                } else {
                    p.hover
                },
            );
        }
        let col = if on { p.text } else { p.text_disabled };
        icon::paint(ui.painter(), seg.center(), *ic, ICON_SIZE, col);
        if sel {
            let pill =
                Rect::from_center_size(pos2(seg.center().x, seg.bottom() - 3.5), vec2(16.0, 3.0));
            ui.painter().rect_filled(pill, 1.5, p.accent);
        }
        focus_ring(ui, &r, p);
        if r.clicked() && !sel {
            *selected = i;
            changed = true;
        }
        let _ = tip(r, tooltip);
    }
    changed
}

/// Subtle icon + chevron button that opens a menu (`menu` fills it with `menu_item`s).
pub fn dropdown_button(
    ui: &mut Ui,
    id_salt: impl Hash + std::fmt::Debug,
    ic: Icon,
    tooltip: &str,
    menu: impl FnOnce(&mut Ui),
) -> Response {
    let p = pal(ui.visuals());
    let enabled = ui.is_enabled();
    let (rect, _) = ui.allocate_exact_size(vec2(48.0, CTRL_H), Sense::hover());
    let r = ui.interact(rect, ui.scope_id().with(id_salt), Sense::click());
    describe(&r, Role::Button, enabled, tooltip, None);
    let open = Popup::is_id_open(ui.ctx(), Popup::default_response_id(&r));
    state_fill(ui, &r, p, open, RADIUS);
    let col = fg(ui, p);
    icon::paint(
        ui.painter(),
        pos2(rect.min.x + 16.0, rect.center().y),
        ic,
        ICON_SIZE,
        col,
    );
    icon::paint(
        ui.painter(),
        pos2(rect.min.x + 33.5, rect.center().y),
        CHEVRON,
        CHEVRON_SIZE,
        if enabled { p.text_dim } else { p.text_disabled },
    );
    focus_ring(ui, &r, p);
    let r = tip(r, tooltip);
    Popup::menu(&r).show(|ui| {
        ui.set_min_width(MENU_W);
        ui.spacing_mut().item_spacing.y = 2.0;
        menu(ui);
    });
    r
}

/// One 32 pt menu row, with an accent bar on the left when selected.
pub fn menu_item(ui: &mut Ui, ic: Option<Icon>, label: &str, selected: bool) -> Response {
    let p = pal(ui.visuals());
    let enabled = ui.is_enabled();
    let r = ui.allocate_response(vec2(MENU_W, CTRL_H), Sense::click());
    describe(&r, Role::MenuItem, enabled, label, Some(selected));
    let inner = r.rect.shrink2(vec2(4.0, 0.0));
    let hovered = Response {
        rect: inner,
        ..r.clone()
    };
    state_fill(ui, &hovered, p, false, RADIUS);
    let col = fg(ui, p);
    let cy = r.rect.center().y;
    if selected {
        let bar = Rect::from_min_size(pos2(inner.min.x, cy - 8.0), vec2(3.0, 16.0));
        ui.painter().rect_filled(bar, 1.5, p.accent);
    }
    let mut x = inner.min.x + 12.0;
    if let Some(ic) = ic {
        icon::paint(ui.painter(), pos2(x + 8.0, cy), ic, ICON_SIZE, col);
        x += 26.0;
    }
    ui.painter().text(
        pos2(x, cy),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(BODY),
        col,
    );
    focus_ring(ui, &hovered, p);
    r
}

/// A full-width settings row: `label` on the left, an on/off switch on the right. Space or a click toggles it;
/// `changed()` is true on the frame it flipped. Disabled looks greyed and does nothing.
pub fn switch(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let p = pal(ui.visuals());
    let enabled = ui.is_enabled();
    let (rect, mut r) = ui.allocate_exact_size(vec2(ui.available_width(), CTRL_H), Sense::click());
    if r.clicked() {
        *on = !*on;
        r.mark_changed();
    }
    describe(&r, Role::CheckBox, enabled, label, Some(*on));
    let col = fg(ui, p);
    ui.painter().text(
        pos2(rect.min.x, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(BODY),
        col,
    );
    let track = Rect::from_center_size(
        pos2(rect.max.x - SWITCH_W / 2.0, rect.center().y),
        vec2(SWITCH_W, SWITCH_H),
    );
    let (fill, line, knob) = match (enabled, *on) {
        (true, true) => (
            p.accent,
            p.accent,
            if ui.visuals().dark_mode {
                p.seg
            } else {
                Color32::WHITE
            },
        ),
        (true, false) => (Color32::TRANSPARENT, p.text_dim, p.text_dim),
        (false, true) => (p.text_disabled, p.text_disabled, p.bar),
        (false, false) => (Color32::TRANSPARENT, p.text_disabled, p.text_disabled),
    };
    ui.painter().rect_filled(track, SWITCH_H / 2.0, fill);
    ui.painter().rect_stroke(
        track,
        SWITCH_H / 2.0,
        Stroke::new(1.0, line),
        StrokeKind::Inside,
    );
    let off_x = track.min.x + SWITCH_H / 2.0;
    let on_x = track.max.x - SWITCH_H / 2.0;
    let (cx, size) = if *on { (on_x, 14.0) } else { (off_x, 12.0) };
    ui.painter()
        .circle_filled(pos2(cx, track.center().y), size / 2.0, knob);
    if enabled && (r.hovered() || r.is_pointer_button_down_on()) {
        ui.painter().rect_filled(
            rect,
            RADIUS,
            if r.is_pointer_button_down_on() {
                p.pressed
            } else {
                p.hover
            },
        );
    }
    focus_ring(ui, &r, p);
    r
}

/// A bordered 176 pt button showing `current` and a chevron; it opens a menu (`menu` fills it with `menu_item`s, the
/// popup closes on a click). `label` is what a screen reader says (the row's label) and `current` its value; the
/// tooltip is for the mouse only. Esc with it open closes only the popup (egui's Modal leaves Esc to an open popup).
pub fn text_dropdown(
    ui: &mut Ui,
    id_salt: impl Hash + std::fmt::Debug,
    label: &str,
    current: &str,
    tooltip: &str,
    menu: impl FnOnce(&mut Ui),
) -> Response {
    let p = pal(ui.visuals());
    let enabled = ui.is_enabled();
    let (rect, _) = ui.allocate_exact_size(vec2(MENU_W, CTRL_H), Sense::hover());
    let r = ui.interact(rect, ui.scope_id().with(id_salt), Sense::click());
    r.widget_info(|| {
        let mut i = WidgetInfo::labeled(Role::ComboBox, enabled, label);
        i.current_text_value = Some(current.to_string());
        i
    });
    ui.painter().rect_filled(rect, RADIUS, p.btn);
    ui.painter().rect_stroke(
        rect,
        RADIUS,
        Stroke::new(1.0, p.btn_border),
        StrokeKind::Inside,
    );
    let open = Popup::is_id_open(ui.ctx(), Popup::default_response_id(&r));
    state_fill(ui, &r, p, open, RADIUS);
    ui.painter().text(
        pos2(rect.min.x + 12.0, rect.center().y),
        Align2::LEFT_CENTER,
        current,
        FontId::proportional(BODY),
        fg(ui, p),
    );
    icon::paint(
        ui.painter(),
        pos2(rect.max.x - 18.0, rect.center().y),
        CHEVRON,
        CHEVRON_SIZE,
        if enabled { p.text_dim } else { p.text_disabled },
    );
    focus_ring(ui, &r, p);
    let r = tip(r, tooltip);
    Popup::menu(&r)
        .align(egui::RectAlign::BOTTOM_END) // wider than the button: grows to the left, stays inside the card
        .show(|ui| {
            ui.set_min_width(MENU_W);
            ui.spacing_mut().item_spacing.y = 2.0;
            menu(ui);
        });
    r
}

/// 36x36 editor tool. `ink`: a Filled glyph and its colour, drawn under the outline (pen, highlighter).
/// `flyout`: show the chevron while selected.
pub fn tool_button(
    ui: &mut Ui,
    ic: Icon,
    ink: Option<(Icon, Color32)>,
    selected: bool,
    flyout: bool,
    tooltip: &str,
) -> Response {
    let p = pal(ui.visuals());
    let enabled = ui.is_enabled();
    let r = ui.allocate_response(vec2(TOOL, TOOL), Sense::click());
    describe(&r, Role::Button, enabled, tooltip, Some(selected));
    if selected {
        ui.painter().rect_filled(r.rect, RADIUS, p.btn);
        ui.painter().rect_stroke(
            r.rect,
            RADIUS,
            Stroke::new(1.0, p.accent),
            StrokeKind::Inside,
        );
        ui.painter().rect_stroke(
            r.rect.shrink(1.0),
            RADIUS - 1,
            Stroke::new(1.0, p.ring_inner),
            StrokeKind::Inside,
        );
    } else {
        state_fill(ui, &r, p, false, RADIUS);
    }
    let up = if selected && flyout { 3.0 } else { 0.0 };
    let c = r.rect.center() - vec2(0.0, up);
    if let Some((filled, color)) = ink {
        icon::paint(ui.painter(), c, filled, ICON_SIZE, color);
    }
    icon::paint(ui.painter(), c, ic, ICON_SIZE, fg(ui, p));
    if selected && flyout {
        icon::paint(
            ui.painter(),
            pos2(c.x, r.rect.bottom() - 8.0),
            CHEVRON,
            CHEVRON_SIZE,
            p.text_dim,
        );
    }
    focus_ring(ui, &r, p);
    tip(r, tooltip)
}

/// 1 px vertical line, 24 pt tall, with `GAP` on each side whatever the layout's item spacing is.
pub fn separator(ui: &mut Ui) {
    let p = pal(ui.visuals());
    let extra = (GAP - ui.spacing().item_spacing.x).max(0.0);
    let (rect, _) = ui.allocate_exact_size(vec2(1.0 + 2.0 * extra, CTRL_H), Sense::hover());
    let (x, y) = (rect.center().x, rect.center().y);
    ui.painter().line_segment(
        [pos2(x, y - 12.0), pos2(x, y + 12.0)],
        Stroke::new(1.0, p.sep),
    );
}

/// Floating toolbar frame (capture overlay, the editor's text bar, the recording bar).
pub fn pill<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal(ui.visuals());
    Frame::new()
        .fill(p.flyout)
        .stroke(Stroke::new(1.0, p.flyout_border))
        .corner_radius(PILL_RADIUS)
        .inner_margin(Margin::same(6))
        .shadow(ui.visuals().popup_shadow)
        .show(ui, |ui| ui.horizontal(add).inner)
        .inner
}

/// A centred sentence with some pieces in fake semibold (egui has no bold face): `(text, bold)`.
pub fn hint(ui: &mut Ui, pieces: &[(impl AsRef<str>, bool)]) -> Response {
    let p = pal(ui.visuals());
    let galleys: Vec<_> = pieces
        .iter()
        .map(|(t, bold)| {
            let g = ui.painter().layout_no_wrap(
                t.as_ref().to_string(),
                FontId::proportional(BODY),
                p.text,
            );
            (g, *bold)
        })
        .collect();
    let total: f32 = galleys.iter().map(|(g, _)| g.size().x).sum();
    let rect = ui.max_rect();
    ui.advance_cursor_after_rect(rect);
    // Hover and the tooltip belong to the text only, not the whole panel (the tooltip is placed under this rect).
    let h = galleys.iter().map(|(g, _)| g.size().y).fold(0.0, f32::max);
    let w = total + 0.5 * galleys.iter().filter(|(_, bold)| *bold).count() as f32; // bold pieces are drawn 0.5 px wider
    let r = ui.interact(
        Rect::from_min_size(
            pos2(rect.center().x - total / 2.0, rect.center().y - h / 2.0),
            vec2(w, h),
        ),
        ui.scope_id().with("hint"),
        Sense::hover(),
    );
    describe(
        &r,
        Role::Label,
        true,
        &pieces.iter().map(|(t, _)| t.as_ref()).collect::<String>(),
        None,
    );
    let mut x = rect.center().x - total / 2.0;
    for (g, bold) in galleys {
        let y = rect.center().y - g.size().y / 2.0;
        let w = g.size().x;
        if bold {
            ui.painter().galley(pos2(x + 0.5, y), g.clone(), p.text);
        }
        ui.painter().galley(pos2(x, y), g, p.text);
        x += w + if bold { 0.5 } else { 0.0 };
    }
    r
}

/// Subtle icon button that opens a menu (the "..." button).
pub fn icon_menu_button(
    ui: &mut Ui,
    ic: Icon,
    tooltip: &str,
    menu: impl FnOnce(&mut Ui),
) -> Response {
    let r = icon_button(ui, ic, tooltip);
    Popup::menu(&r).show(|ui| {
        ui.set_min_width(MENU_W);
        ui.spacing_mut().item_spacing.y = 2.0;
        menu(ui);
    });
    r
}
