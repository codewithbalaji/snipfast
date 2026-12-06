//! Theme (dark and light palettes), icon font and toolbar widgets. Depends only on eframe, so the UI gallery example
//! can include this folder with `#[path]`.
mod icon;
mod widgets;

pub use icon::*;
pub use widgets::*;

use eframe::egui::{
    self, Color32, Context, FontData, FontFamily, FontId, FontInsert, FontPriority,
    InsertFontFamily, Stroke, TextStyle, Theme, Visuals,
};

pub const BAR_H: f32 = 46.0;
pub const CTRL_H: f32 = 32.0;
pub const ICON_SIZE: f32 = 20.0;
pub const CHEVRON_SIZE: f32 = 12.0;
pub const RADIUS: u8 = 4;
pub const PILL_RADIUS: u8 = 8;
pub const PAD_X: f32 = 16.0;
pub const GAP: f32 = 8.0;
/// Where the canvas image stops from the window edge in the editor.
pub const CANVAS_PAD: f32 = 24.0;

pub struct Palette {
    pub bar: Color32,
    pub home: Color32,
    pub canvas: Color32,
    pub btn: Color32,
    pub btn_border: Color32,
    pub seg: Color32,
    pub seg_border: Color32,
    pub seg_sel: Color32,
    pub seg_sel_border: Color32,
    pub accent: Color32,
    pub sep: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub text_disabled: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub flyout: Color32,
    pub flyout_border: Color32,
    pub ring_inner: Color32,
}

/// SnipFast accent (underline, selected-row bar, focus ring, New icon). Contrast on the bar/button backgrounds:
/// dark 5.3 to 6.5:1, light 3.1 to 3.6:1 (graphics only: the accent is never used for text).
const ACCENT_DARK: u32 = 0xFF7A45;
const ACCENT_LIGHT: u32 = 0xE8590C;

const fn rgb(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

pub static DARK: Palette = Palette {
    bar: rgb(0x202020),
    home: rgb(0x272727),
    canvas: rgb(0x2C2C2C),
    btn: rgb(0x2D2D2D),
    btn_border: rgb(0x333333),
    seg: rgb(0x1D1D1D),
    seg_border: rgb(0x2C2C2C),
    seg_sel: rgb(0x2A2A2A),
    seg_sel_border: rgb(0x3C3C3C),
    accent: rgb(ACCENT_DARK),
    sep: rgb(0x313131),
    text: Color32::WHITE,
    text_dim: rgb(0xC5C5C5),
    text_disabled: rgb(0x676767),
    hover: Color32::from_rgba_premultiplied(15, 15, 15, 15),
    pressed: Color32::from_rgba_premultiplied(10, 10, 10, 10),
    flyout: rgb(0x2C2C2C),
    flyout_border: rgb(0x3D3D3D),
    ring_inner: rgb(0x454545),
};

pub static LIGHT: Palette = Palette {
    bar: rgb(0xF3F3F3),
    home: rgb(0xF9F9F9),
    canvas: rgb(0xE6E6E6),
    btn: rgb(0xFBFBFB),
    btn_border: rgb(0xE0E0E0),
    seg: rgb(0xEFEFEF),
    seg_border: rgb(0xE0E0E0),
    seg_sel: rgb(0xFFFFFF),
    seg_sel_border: rgb(0xD6D6D6),
    accent: rgb(ACCENT_LIGHT),
    sep: rgb(0xE0E0E0),
    text: rgb(0x1A1A1A),
    text_dim: rgb(0x5C5C5C),
    text_disabled: rgb(0xA0A0A0),
    hover: Color32::from_rgba_premultiplied(0, 0, 0, 10),
    pressed: Color32::from_rgba_premultiplied(0, 0, 0, 7),
    flyout: rgb(0xF9F9F9),
    flyout_border: rgb(0xD9D9D9),
    ring_inner: rgb(0xD0D0D0),
};

pub fn pal(v: &Visuals) -> &'static Palette {
    if v.dark_mode { &DARK } else { &LIGHT }
}

fn visuals(base: Visuals, p: &Palette) -> Visuals {
    let mut v = base;
    // Disabled controls draw their own dimmed colours; egui's extra fade on top would double it.
    v.disabled_alpha = 1.0;
    v.panel_fill = p.bar;
    v.window_fill = p.flyout;
    v.window_stroke = Stroke::new(1.0, p.flyout_border);
    v.window_corner_radius = PILL_RADIUS.into();
    v.menu_corner_radius = PILL_RADIUS.into();
    v.selection.bg_fill = p.accent.gamma_multiply(0.45);
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.hyperlink_color = p.accent;
    // egui draws a panel's edge line with this stroke, so it becomes the toolbar border.
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.sep);
    v.widgets.noninteractive.fg_stroke.color = p.text;
    v.widgets.inactive.fg_stroke.color = p.text;
    v.widgets.hovered.fg_stroke.color = p.text;
    v.widgets.active.fg_stroke.color = p.text;
    v.widgets.inactive.weak_bg_fill = p.btn;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, p.btn_border);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, p.btn_border);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = RADIUS.into();
    }
    v
}

/// Fonts, both palettes and the text sizes. Call once per `run_native` creator. The theme follows the system.
pub fn install(ctx: &Context) {
    for (name, bytes) in [
        (
            FAMILY_REGULAR,
            &include_bytes!("../../assets/fonts/fluent-regular.subset.ttf")[..],
        ),
        (
            FAMILY_FILLED,
            &include_bytes!("../../assets/fonts/fluent-filled.subset.ttf")[..],
        ),
    ] {
        ctx.add_font(FontInsert::new(
            name,
            FontData::from_static(bytes),
            vec![InsertFontFamily {
                family: FontFamily::Name(name.into()),
                priority: FontPriority::Highest,
            }],
        ));
    }
    ctx.set_visuals_of(Theme::Dark, visuals(Visuals::dark(), &DARK));
    ctx.set_visuals_of(Theme::Light, visuals(Visuals::light(), &LIGHT));
    for t in [Theme::Dark, Theme::Light] {
        ctx.style_mut_of(t, |s| {
            s.text_styles
                .insert(TextStyle::Body, FontId::proportional(14.0));
            s.text_styles
                .insert(TextStyle::Button, FontId::proportional(14.0));
            s.text_styles
                .insert(TextStyle::Small, FontId::proportional(12.0));
            s.spacing.item_spacing = egui::vec2(GAP, 6.0);
        });
    }
    // X11 has no theme detection (always dark); this also lets scripts/ui-shots.sh render the light theme.
    match std::env::var("SNIPFAST_THEME").as_deref() {
        Ok("light") => ctx.set_theme(Theme::Light),
        Ok("dark") => ctx.set_theme(Theme::Dark),
        _ => {}
    }
}

/// True when `SNIPFAST_THEME=light|dark` is set: it wins over the Settings choice (X11 has no theme detection).
#[allow(dead_code)] // the Settings card uses these two (next commits)
pub fn theme_forced() -> bool {
    matches!(
        std::env::var("SNIPFAST_THEME").as_deref(),
        Ok("light" | "dark")
    )
}

/// The user's theme choice from Settings, applied live. A no-op while `SNIPFAST_THEME` is forcing one.
#[allow(dead_code)]
pub fn set_theme_pref(ctx: &Context, pref: egui::ThemePreference) {
    if !theme_forced() {
        ctx.set_theme(pref);
    }
}

/// Where the centre group of a toolbar starts (x from the bar's content left), centred in the gap between the left
/// and right groups. `None` when it does not fit with `GAP` on both sides: the caller wraps instead.
pub fn bar_layout(avail: f32, left: f32, centre: f32, right: f32) -> Option<f32> {
    let gap = avail - left - right;
    (centre + 2.0 * GAP <= gap).then(|| left + (gap - centre) / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_layout_centres_in_the_gap_and_wraps_when_narrow() {
        // 1000 wide, 200 left, 100 right: the gap is 700 wide, a 300 group starts 200 + 200 in.
        assert_eq!(bar_layout(1000.0, 200.0, 300.0, 100.0), Some(400.0));
        // exactly fits with GAP both sides
        assert_eq!(
            bar_layout(300.0 + 2.0 * GAP + 300.0, 200.0, 300.0, 100.0),
            Some(200.0 + GAP)
        );
        // one point short
        assert_eq!(
            bar_layout(300.0 + 2.0 * GAP + 299.0, 200.0, 300.0, 100.0),
            None
        );
        assert_eq!(bar_layout(100.0, 200.0, 300.0, 100.0), None);
    }

    /// Every icon const exists in its font, and its codepoint and font match the committed manifest.
    #[test]
    fn every_icon_has_a_glyph_and_matches_the_manifest() {
        let ctx = Context::default();
        install(&ctx);
        ctx.run_ui(Default::default(), |_| {})
            .drop_without_applying_deltas(); // fonts are built on the first pass
        let manifest = include_str!("../../assets/fonts/fluent-icons.txt");
        for (name, icon) in ALL {
            let line = manifest
                .lines()
                .find(|l| l.split(' ').next() == Some(name))
                .unwrap_or_else(|| panic!("{name} is not in the manifest"));
            let mut f = line.split(' ');
            let cp = u32::from_str_radix(f.nth(1).unwrap().trim_start_matches("U+"), 16).unwrap();
            let kind = f.next().unwrap();
            assert_eq!(icon.ch as u32, cp, "{name} codepoint");
            assert_eq!(icon.filled, kind == "filled", "{name} font");
            assert!(
                ctx.fonts_mut(|f| f.has_glyph(&font(*icon, ICON_SIZE), icon.ch)),
                "{name} has no glyph"
            );
        }
    }
}
