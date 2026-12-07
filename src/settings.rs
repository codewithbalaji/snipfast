//! The Settings card in the main window: the only caller of `config::set` (S-CONFIG, docs/configuration.md).
//! Each control applies on change and writes only its own key. This file never touches the screenshot permission:
//! its permission row just asks the main window to open the permission card.
use crate::config::{self, Config, ThemePref};
use crate::ui::{self, Palette};
use eframe::egui::{self, Context, Layout, Modal, RichText, Ui};

/// What the card asks the main window to do.
pub enum Out {
    /// A change was written; the card shows this config.
    Saved(Config),
    /// "Manage..." on the permission row: close the card, open the permission card.
    OpenPermission,
    Close,
}

#[derive(Clone, Copy, PartialEq)]
enum Section {
    Appearance,
    Snipping,
    Privacy,
    #[cfg(target_os = "linux")]
    Video,
}

pub struct SettingsState {
    /// The values the controls show: read fresh from the file when the card opens, then the last good write.
    cfg: Config,
    /// Set when the file cannot be used: nothing is editable.
    banner: Option<config::Why>,
    /// The last failed write and the section it belongs to.
    err: Option<(Section, String)>,
}

impl SettingsState {
    /// Checks the file now. `live`: what the app runs with, shown (read-only) when the file cannot be used.
    pub fn open(live: &Config) -> Self {
        match config::check() {
            Ok(cfg) => SettingsState {
                cfg,
                banner: None,
                err: None,
            },
            Err(why) => SettingsState {
                cfg: live.clone(),
                banner: Some(why),
                err: None,
            },
        }
    }
}

const THEMES: [(ThemePref, &str); 3] = [
    (ThemePref::System, "System"),
    (ThemePref::Light, "Light"),
    (ThemePref::Dark, "Dark"),
];

#[cfg(target_os = "linux")]
/// Minutes offered for "Stop serving the clipboard after" (0 = no limit). Other values from a hand edit are shown
/// as they are and stay until the user picks one of these.
const LINGER_CHOICES: [u32; 5] = [0, 1, 5, 15, 60];

#[cfg(target_os = "linux")]
fn linger_label(mins: u32) -> String {
    match mins {
        0 => "No limit".into(),
        1 => "1 minute".into(),
        n => format!("{n} minutes"),
    }
}

fn theme_label(t: ThemePref) -> &'static str {
    THEMES
        .iter()
        .find(|(x, _)| *x == t)
        .map_or("System", |p| p.1)
}

fn header(ui: &mut Ui, p: &Palette, text: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(text).size(12.0).color(p.text_dim));
}

fn caption(ui: &mut Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).size(12.0).color(p.text_dim));
}

/// A label on the left, a control on the right.
fn row(ui: &mut Ui, label: &str, control: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(ui::CTRL_H);
        // A disabled Ui does not grey plain labels.
        let p = ui::pal(ui.visuals());
        let col = if ui.is_enabled() {
            p.text
        } else {
            p.text_disabled
        };
        ui.label(RichText::new(label).color(col));
        ui.with_layout(Layout::right_to_left(egui::Align::Center), control);
    });
}

fn inline_error(ui: &mut Ui, st: &SettingsState, section: Section) {
    if let Some((s, msg)) = &st.err
        && *s == section
    {
        // Fluent's critical foreground on each theme (egui's own error red is far too loud).
        let c = if ui.visuals().dark_mode {
            egui::Color32::from_rgb(0xFF, 0x99, 0xA4)
        } else {
            egui::Color32::from_rgb(0xC4, 0x2B, 0x1C)
        };
        ui.label(RichText::new(msg).color(c));
    }
}

/// Writes one key. On failure the controls keep the last good value and the section shows the error.
fn apply(st: &mut SettingsState, section: Section, f: impl FnOnce(&mut Config)) -> Option<Out> {
    match config::set(f) {
        Ok(c) => {
            st.cfg = c.clone();
            st.err = None;
            Some(Out::Saved(c))
        }
        Err(e) => {
            st.err = Some((section, e));
            None
        }
    }
}

/// Draws the card. `permission_row`: the main window offers the screenshot permission card here.
pub fn show(st: &mut SettingsState, ctx: &Context, permission_row: bool) -> Option<Out> {
    let p = ui::pal(&ctx.global_style().visuals);
    let mut out = None;
    let r = Modal::new(egui::Id::unique("settings-card"))
        .frame(crate::about::modal_frame(ctx, p))
        .show(ctx, |ui| {
            ui.set_width(520.0);
            ui.horizontal(|ui| {
                ui.heading("Settings");
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui::icon_button(ui, ui::DISMISS, "Close (Esc)").clicked() {
                        out = Some(Out::Close);
                    }
                });
            });
            if let Some(why) = st.banner {
                banner(ui, p, why);
            }
            // Card chrome and the notice (when there is one) stay outside the scroll area.
            let chrome = if st.banner.is_some() { 230.0 } else { 150.0 };
            let max_h = (ctx.content_rect().height() - chrome).max(160.0);
            egui::ScrollArea::vertical()
                .max_height(max_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if let Some(o) = controls(st, ui, p, permission_row) {
                        out = Some(o);
                    }
                });
            ui.add_space(8.0);
            ui.separator();
            if let Some(path) = config::config_path() {
                let home = config::abs(std::env::var_os("HOME"));
                ui.add(
                    egui::Label::new(
                        RichText::new(shown_path(&path, home.as_deref()))
                            .size(12.0)
                            .color(p.text_dim),
                    )
                    .selectable(true),
                );
            }
            caption(ui, p, "Changes apply to the next snip.");
        });
    out.or_else(|| r.should_close().then_some(Out::Close))
}

/// The file's path for the footer: `~/...` under the home folder on Linux, the full path elsewhere.
fn shown_path(path: &std::path::Path, home: Option<&std::path::Path>) -> String {
    match home.and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) if cfg!(target_os = "linux") => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

fn banner(ui: &mut Ui, p: &Palette, why: config::Why) {
    ui.add_space(8.0);
    egui::Frame::new()
        .fill(p.btn)
        .stroke(egui::Stroke::new(1.0, p.accent))
        .corner_radius(ui::RADIUS)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(why.title());
            caption(ui, p, why.note());
        });
}

fn controls(st: &mut SettingsState, ui: &mut Ui, p: &Palette, permission_row: bool) -> Option<Out> {
    let mut out = None;
    let cur = st.cfg.clone();
    // A banner (file unusable) switches the config controls off; the permission row has nothing to do with the file.
    ui.add_enabled_ui(st.banner.is_none(), |ui| {
        header(ui, p, "APPEARANCE");
        let forced = ui::theme_forced();
        ui.add_enabled_ui(!forced, |ui| {
            row(ui, "Theme", |ui| {
                let tip = if forced {
                    "Set by SNIPFAST_THEME"
                } else {
                    "Theme"
                };
                ui::text_dropdown(ui, "theme", "Theme", theme_label(cur.theme), tip, |ui| {
                    for (t, name) in THEMES {
                        if ui::menu_item(ui, None, name, cur.theme == t).clicked() {
                            out = apply(st, Section::Appearance, |c| c.theme = t);
                        }
                    }
                });
            });
        });
        inline_error(ui, st, Section::Appearance);

        header(ui, p, "SNIPPING");
        let mut v = cur.auto_copy;
        if ui::switch(ui, &mut v, "Copy each snip to the clipboard").changed() {
            out = apply(st, Section::Snipping, |c| c.auto_copy = v);
        }
        #[cfg(target_os = "linux")]
        if let Some(o) = start_mode_row(st, ui, p, &cur) {
            out = Some(o);
        }
        inline_error(ui, st, Section::Snipping);

        header(ui, p, "CLIPBOARD AND PRIVACY");
        let mut v = cur.clipboard_history;
        if ui::switch(ui, &mut v, "Let clipboard history keep snips").changed() {
            out = apply(st, Section::Privacy, |c| c.clipboard_history = v);
        }
        if crate::platform::wayland() {
            caption(ui, p, "Off also hides Window snips on Wayland.");
        }
        #[cfg(target_os = "linux")]
        if let Some(o) = linger_row(st, ui, &cur) {
            out = Some(o);
        }
        inline_error(ui, st, Section::Privacy);
    });
    if permission_row {
        row(ui, "Screenshot permission", |ui| {
            let manage = egui::Button::new("Manage\u{2026}").min_size(egui::vec2(96.0, ui::CTRL_H));
            if ui.add(manage).clicked() {
                out = Some(Out::OpenPermission);
            }
        });
    }
    #[cfg(target_os = "linux")]
    ui.add_enabled_ui(st.banner.is_none(), |ui| {
        header(ui, p, "VIDEO");
        let mut v = cur.record_cursor;
        if ui::switch(ui, &mut v, "Show the mouse cursor").changed() {
            out = apply(st, Section::Video, |c| c.record_cursor = v);
        }
        caption(
            ui,
            p,
            "Microphone and system sound are chosen on the bar each time.",
        );
        inline_error(ui, st, Section::Video);
    });
    out
}

/// Linux: the mode of snips the hotkey or the tray starts (the daemon reads it for each trigger). When the file says
/// Window but Window is not offered (history off on Wayland), the daemon opens Rectangle, and so does this row say.
#[cfg(target_os = "linux")]
fn start_mode_row(st: &mut SettingsState, ui: &mut Ui, p: &Palette, cur: &Config) -> Option<Out> {
    use crate::Mode;
    use crate::home::{WAYLAND_WINDOW_NOTE, mode_label};
    let mut out = None;
    let shown = crate::daemon::trigger_mode(Some(cur.clone()), crate::platform::wayland());
    row(ui, "Hotkey and tray start", |ui| {
        let tip = "Mode of snips started by the hotkey or the tray";
        let label = "Hotkey and tray start";
        ui::text_dropdown(ui, "start_mode", label, mode_label(shown), tip, |ui| {
            for m in [
                Mode::Rect,
                Mode::Window,
                Mode::Free,
                Mode::Full,
                Mode::Video,
            ] {
                if m == Mode::Window && !crate::window_allowed(cur) {
                    continue;
                }
                let mut r = ui::menu_item(ui, None, mode_label(m), shown == m);
                if m == Mode::Window && crate::platform::wayland() {
                    r = r.on_hover_text(WAYLAND_WINDOW_NOTE);
                }
                if r.clicked() {
                    out = apply(st, Section::Snipping, |c| c.default_mode = m);
                }
            }
        });
    });
    if shown != cur.default_mode {
        caption(
            ui,
            p,
            "Window is off while clipboard history is off; the hotkey opens Rectangle.",
        );
    }
    out
}

/// Linux: how long the process keeps serving the clipboard after a snip.
#[cfg(target_os = "linux")]
fn linger_row(st: &mut SettingsState, ui: &mut Ui, cur: &Config) -> Option<Out> {
    let mut out = None;
    row(ui, "Stop serving the clipboard after", |ui| {
        let now = linger_label(cur.clipboard_linger_max_mins);
        ui::text_dropdown(
            ui,
            "linger",
            "Stop serving the clipboard after",
            &now,
            "How long SnipFast keeps the clipboard after a snip",
            |ui| {
                for mins in LINGER_CHOICES {
                    let on = cur.clipboard_linger_max_mins == mins;
                    if ui::menu_item(ui, None, &linger_label(mins), on).clicked() {
                        out = apply(st, Section::Privacy, |c| c.clipboard_linger_max_mins = mins);
                    }
                }
            },
        );
    });
    out
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn footer_path_is_short_under_home() {
        use std::path::Path;
        let p = Path::new("/home/user/.config/snipfast/config.toml");
        assert_eq!(
            shown_path(p, Some(Path::new("/home/user"))),
            "~/.config/snipfast/config.toml"
        );
        assert_eq!(
            shown_path(p, Some(Path::new("/home/other"))),
            p.display().to_string()
        );
        assert_eq!(shown_path(p, None), p.display().to_string());
    }

    #[test]
    fn linger_labels() {
        assert_eq!(linger_label(0), "No limit");
        assert_eq!(linger_label(1), "1 minute");
        assert_eq!(linger_label(5), "5 minutes");
        assert_eq!(linger_label(7), "7 minutes");
    }
}
