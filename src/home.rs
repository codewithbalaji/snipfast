//! The main window (screen-1): New, the photo/video toggle, a shape and a delay dropdown. Also the New controls
//! the editor reuses.
use crate::Mode;
use crate::ui::{self, Icon};
use eframe::egui::{self, Key, Layout, Modifiers};

/// Tooltip on every Window choice on Wayland: what GNOME's own screenshot tool does besides handing us the image.
pub const WAYLAND_WINDOW_NOTE: &str = "GNOME's screenshot tool takes this snip. It also copies it to the clipboard (clipboard history can see it), saves a PNG that SnipFast deletes (kept if you deny Share), adds a Recent files entry and shows a notification.";

const NO_VIDEO_TIP: &str = "Screen recording is not available on Windows yet";

pub struct HomeState {
    pub mode: Mode,
    pub delay: u32,
    /// The pieces of the shortcut in the hint, e.g. `["Super", "Shift", "S"]` (empty in the placeholder states).
    pub keys: Vec<String>,
    /// The About dialog is open.
    pub about: bool,
}

impl HomeState {
    pub fn new(mode: Mode, delay: u32, keys: Vec<String>) -> Self {
        HomeState {
            mode,
            delay,
            keys,
            about: false,
        }
    }
}

const DELAYS: [u32; 4] = [0, 3, 5, 10];

pub fn mode_label(m: Mode) -> &'static str {
    match m {
        Mode::Rect => "Rectangle",
        Mode::Window => "Window",
        Mode::Free => "Freeform",
        Mode::Full => "Full screen",
        Mode::Video => "Video",
    }
}

fn mode_icon(m: Mode) -> Icon {
    match m {
        Mode::Rect | Mode::Video => ui::RECT,
        Mode::Window => ui::WINDOW,
        Mode::Free => ui::FREE,
        Mode::Full => ui::FULL,
    }
}

pub fn delay_label(d: u32) -> String {
    match d {
        0 => "No delay".into(),
        d => format!("{d} seconds"),
    }
}

fn delay_icon(d: u32) -> Icon {
    match d {
        0 => ui::DELAY0,
        1..=3 => ui::DELAY3,
        4..=5 => ui::DELAY5,
        _ => ui::DELAY10,
    }
}

/// The shortcut pieces for the hint (see `daemon::hint_parts`; the window's own Ctrl+N where there is no daemon).
pub fn hint_keys(hotkey: &str) -> Vec<String> {
    #[cfg(target_os = "linux")]
    return crate::daemon::hint_parts(hotkey);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = hotkey;
        vec!["Ctrl".into(), "N".into()]
    }
}

/// `New`, the photo/video toggle and the two dropdowns. True when New was pressed. `window`: offer Window (see
/// `window_allowed`). `labelled`: the main window's "+ New" button; the editor passes false for the icon-only one.
pub fn new_controls(
    ui: &mut egui::Ui,
    mode: &mut Mode,
    delay: &mut u32,
    window: bool,
    labelled: bool,
) -> bool {
    let accent = ui::pal(ui.visuals()).accent;
    let new = if labelled {
        ui::icon_text_button(ui, ui::ADD, Some(accent), "New", "New snip (Ctrl+N)")
    } else {
        ui::icon_button_filled(ui, ui::ADD, accent, "New snip (Ctrl+N)")
    }
    .clicked();
    ui.add_space(ui::GAP);
    let video_ok = cfg!(target_os = "linux");
    let mut sel = usize::from(*mode == Mode::Video);
    let video_tip = if video_ok { "Record" } else { NO_VIDEO_TIP };
    if ui::segmented(
        ui,
        &[(ui::CAMERA, "Snip", true), (ui::VIDEO, video_tip, video_ok)],
        &mut sel,
    ) {
        // Back to camera resets the shape to Rectangle instead of remembering it.
        *mode = if sel == 1 { Mode::Video } else { Mode::Rect };
    }
    ui.add_space(ui::GAP);
    let video = *mode == Mode::Video;
    ui.add_enabled_ui(!video, |ui| {
        ui::dropdown_button(
            ui,
            "snip_mode",
            mode_icon(*mode),
            if video {
                "Set the area in the capture window"
            } else {
                "Capture mode"
            },
            |ui| {
                for m in [Mode::Rect, Mode::Window, Mode::Full, Mode::Free] {
                    if m == Mode::Window && !window {
                        continue;
                    }
                    let mut r = ui::menu_item(ui, Some(mode_icon(m)), mode_label(m), *mode == m);
                    if m == Mode::Window && crate::platform::wayland() {
                        r = r.on_hover_text(WAYLAND_WINDOW_NOTE);
                    }
                    if r.clicked() {
                        *mode = m;
                    }
                }
            },
        )
    });
    ui::dropdown_button(ui, "snip_delay", delay_icon(*delay), "Delay", |ui| {
        for d in DELAYS {
            if ui::menu_item(ui, None, &delay_label(d), *delay == d).clicked() {
                *delay = d;
            }
        }
    });
    new
}

/// Draws the window. True = start a new snip (button or Ctrl+N; shortcuts are off while a widget wants the keyboard
/// or a handoff is pending).
pub fn ui(st: &mut HomeState, ui: &mut egui::Ui, handing_off: bool, window: bool) -> bool {
    let ctx = ui.ctx().clone();
    let mut new = false;
    egui::Panel::top("home_bar")
        .frame(ui::bar_frame(ui.visuals()))
        .exact_size(ui::BAR_H)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                new = new_controls(ui, &mut st.mode, &mut st.delay, window, true);
                ui::separator(ui);
                ui.add_enabled(false, |ui: &mut egui::Ui| {
                    ui::icon_button(ui, ui::TEXT_ACTIONS, "Text actions: open a snip first")
                });
                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    ui::icon_menu_button(ui, ui::MORE, "More", |ui| {
                        if ui::menu_item(ui, Some(ui::ABOUT), "About", false).clicked() {
                            st.about = true;
                        }
                    });
                });
            });
        });
    egui::CentralPanel::default()
        .frame(ui::home_frame(ui.visuals()))
        .show(ui, |ui| {
            let mut pieces = vec![
                ("Press ".to_string(), false),
                ("New".into(), true),
                (" or ".into(), false),
            ];
            for (i, k) in st.keys.iter().enumerate() {
                if i > 0 {
                    pieces.push(("+".into(), false));
                }
                pieces.push((k.clone(), true));
            }
            pieces.push((" to take a screenshot".into(), false));
            let r = ui::hint(ui, &pieces);
            if cfg!(target_os = "linux") && st.keys.len() > 1 {
                r.on_hover_text(
                    "The default shortcut. If you changed it in your system settings, use that one.",
                );
            }
        });
    crate::about::show(&ctx, &mut st.about, &st.keys.join("+"));
    if !handing_off && !st.about && !ctx.egui_wants_keyboard_input() {
        new |= ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N));
    }
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_labels_and_icons() {
        assert_eq!(delay_label(0), "No delay");
        assert_eq!(delay_label(5), "5 seconds");
        assert_eq!(delay_icon(0), ui::DELAY0);
        assert_eq!(delay_icon(3), ui::DELAY3);
        assert_eq!(delay_icon(5), ui::DELAY5);
        assert_eq!(delay_icon(10), ui::DELAY10);
        assert_eq!(
            delay_icon(30),
            ui::DELAY10,
            "an odd --delay still shows an icon"
        );
    }
}
