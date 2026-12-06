//! The main window (screen-1): New, a mode dropdown and a delay dropdown. Also the New controls the editor reuses.
use crate::Mode;
use eframe::egui::{self, Key, Modifiers};

/// Tooltip on every Window choice on Wayland: what GNOME's own screenshot tool does besides handing us the image.
pub const WAYLAND_WINDOW_NOTE: &str = "GNOME's screenshot tool takes this snip. It also copies it to the clipboard (clipboard history can see it), saves a PNG that snip deletes (kept if you deny Share), adds a Recent files entry and shows a notification.";

pub struct HomeState {
    pub mode: Mode,
    pub delay: u32,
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

pub fn delay_label(d: u32) -> String {
    if d == 0 {
        "No delay".into()
    } else {
        format!("{d} s")
    }
}

/// `+ New` and the two dropdowns. True when New was pressed. `window`: offer Window (see `window_allowed`).
pub fn new_controls(ui: &mut egui::Ui, mode: &mut Mode, delay: &mut u32, window: bool) -> bool {
    let new = ui.button("+ New").clicked();
    egui::ComboBox::from_id_salt("snip_mode")
        .selected_text(mode_label(*mode))
        .show_ui(ui, |ui| {
            for m in [
                Mode::Rect,
                Mode::Window,
                Mode::Full,
                Mode::Free,
                Mode::Video,
            ] {
                if m == Mode::Window && !window || m == Mode::Video && !cfg!(target_os = "linux") {
                    continue;
                }
                let r = ui.selectable_value(mode, m, mode_label(m));
                if m == Mode::Window && crate::platform::wayland() {
                    r.on_hover_text(WAYLAND_WINDOW_NOTE);
                }
            }
        });
    egui::ComboBox::from_id_salt("snip_delay")
        .selected_text(delay_label(*delay))
        .show_ui(ui, |ui| {
            for d in DELAYS {
                ui.selectable_value(delay, d, delay_label(d));
            }
        });
    new
}

/// Draws the window. True = start a new snip (button or Ctrl+N; shortcuts are off while a widget wants the keyboard
/// or a handoff is pending).
pub fn ui(st: &mut HomeState, ui: &mut egui::Ui, handing_off: bool, window: bool) -> bool {
    let ctx = ui.ctx().clone();
    let mut new = false;
    egui::Panel::top("home_bar").show(ui, |ui| {
        ui.horizontal(|ui| new = new_controls(ui, &mut st.mode, &mut st.delay, window));
    });
    egui::CentralPanel::default().show(ui, |ui| {
        ui.centered_and_justified(|ui| ui.label("Press New to start a snip"));
    });
    if !handing_off && !ctx.egui_wants_keyboard_input() {
        new |= ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N));
    }
    new
}
