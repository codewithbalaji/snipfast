//! The main window (screen-1): New, the photo/video toggle, a shape and a delay dropdown. Also the New controls
//! the editor reuses.
use crate::Mode;
use crate::ui::{self, Icon};
use eframe::egui::{self, Key, Layout, Modifiers};

/// Tooltip on every Window choice on Wayland: what GNOME's own screenshot tool does besides handing us the image.
pub const WAYLAND_WINDOW_NOTE: &str = "GNOME's screenshot tool takes this snip. It also copies it to the clipboard (clipboard history can see it), saves a PNG that SnipFast deletes (kept if you deny Share), adds a Recent files entry and shows a notification.";

const NO_VIDEO_TIP: &str = "Screen recording is coming soon on Windows";

pub struct HomeState {
    pub mode: Mode,
    pub delay: u32,
    /// The pieces of the shortcut in the hint, e.g. `["Super", "Shift", "S"]` (empty in the placeholder states).
    pub keys: Vec<String>,
    /// The About dialog is open.
    pub about: bool,
    /// The Settings card is open.
    settings: Option<crate::settings::SettingsState>,
    /// The config as last written by the Settings card (the app's own copy is the one read at start).
    pub live: Option<crate::config::Config>,
    /// The permission card is open (Linux, Wayland session).
    #[cfg(target_os = "linux")]
    perm: Option<crate::perm::CardState>,
    /// The launch-time read of the permission store; the first-run card opens from its answer.
    #[cfg(target_os = "linux")]
    onboard_rx: Option<std::sync::mpsc::Receiver<crate::perm::Perm>>,
}

impl HomeState {
    pub fn new(mode: Mode, delay: u32, keys: Vec<String>) -> Self {
        HomeState {
            mode,
            delay,
            keys,
            about: false,
            settings: None,
            live: None,
            #[cfg(target_os = "linux")]
            perm: None,
            #[cfg(target_os = "linux")]
            onboard_rx: None,
        }
    }

    /// Main window start: on GNOME Wayland without an onboarding marker, read the permission once. The card opens
    /// only when it is unset or turned off. Writes nothing (S-MARKER).
    pub fn onboard(&mut self) {
        #[cfg(target_os = "linux")]
        if crate::perm::gnome_wayland() && crate::perm::read_marker() == crate::perm::Marker::None {
            self.onboard_rx = Some(crate::perm::get_async());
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
pub fn ui(
    st: &mut HomeState,
    ui: &mut egui::Ui,
    handing_off: bool,
    cfg: &crate::config::Config,
    wayland_backend: bool,
) -> bool {
    let ctx = ui.ctx().clone();
    let window = crate::window_allowed(st.live.as_ref().unwrap_or(cfg));
    let mut new = false;
    let mut open_settings = false;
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
                        if ui::menu_item(ui, Some(ui::SETTINGS), "Settings", false).clicked() {
                            open_settings = true;
                        }
                        #[cfg(target_os = "linux")]
                        if manage_permission() {
                            ui.set_min_width(250.0); // the longer entry must not touch the edge
                            if ui::menu_item(ui, Some(ui::CAMERA), "Screenshot permission", false)
                                .clicked()
                            {
                                open_perm_card(st);
                            }
                        }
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
    settings_card(st, &ctx);
    #[cfg(target_os = "linux")]
    perm_card(st, &ctx, wayland_backend, handing_off);
    #[cfg(not(target_os = "linux"))]
    let _ = wayland_backend;
    #[cfg(target_os = "linux")]
    let perm_open = st.perm.is_some();
    #[cfg(not(target_os = "linux"))]
    let perm_open = false;
    // Shortcuts are off while a card is open, a handoff is pending or a widget wants the keyboard.
    if !handing_off
        && !st.about
        && !perm_open
        && st.settings.is_none()
        && !ctx.egui_wants_keyboard_input()
    {
        new |= ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N));
        open_settings |= ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Comma));
    }
    if open_settings && !handing_off && !st.about && !perm_open && st.settings.is_none() {
        st.settings = Some(crate::settings::SettingsState::open(
            st.live.as_ref().unwrap_or(cfg),
        ));
    }
    new
}

/// Where the Window choice goes after a Settings change: back to Rectangle when Window is no longer offered.
fn mode_after_save(mode: Mode, clipboard_history: bool, wayland: bool) -> Mode {
    if mode == Mode::Window && !crate::window_ok(clipboard_history, wayland) {
        Mode::Rect
    } else {
        mode
    }
}

/// The Settings card. A saved change is applied here: the live copy, the Window pick and the theme.
fn settings_card(st: &mut HomeState, ctx: &egui::Context) {
    use crate::settings::Out;
    let Some(card) = &mut st.settings else { return };
    match crate::settings::show(card, ctx, can_manage_permission()) {
        Some(Out::Saved(c)) => {
            st.mode = mode_after_save(st.mode, c.clipboard_history, crate::platform::wayland());
            ui::set_theme_pref(ctx, c.theme.egui());
            st.live = Some(c);
        }
        Some(Out::OpenPermission) => {
            st.settings = None;
            #[cfg(target_os = "linux")]
            open_perm_card(st);
        }
        Some(Out::Close) => st.settings = None,
        None => {}
    }
}

/// The permission card is offered (menu entry and Settings row): Linux, Wayland session on GNOME.
#[cfg(target_os = "linux")]
fn manage_permission() -> bool {
    crate::perm::gnome_wayland()
}

fn can_manage_permission() -> bool {
    #[cfg(target_os = "linux")]
    return manage_permission();
    #[cfg(not(target_os = "linux"))]
    false
}

/// Opens the permission card (the menu entry and the Settings row share this).
#[cfg(target_os = "linux")]
fn open_perm_card(st: &mut HomeState) {
    st.onboard_rx = None;
    st.perm = Some(crate::perm::CardState::checking());
}

/// The first-run card (from the launch-time read) and the menu card, in one modal. The marker follows
/// `perm::marker_after`. Esc and a click outside are Later, except while Allow or Remove runs.
#[cfg(target_os = "linux")]
fn perm_card(st: &mut HomeState, ctx: &egui::Context, wayland_backend: bool, handing_off: bool) {
    use crate::perm::{self, Choice, Marker};
    if let Some(rx) = &st.onboard_rx {
        match rx.try_recv() {
            Ok(p) => {
                st.onboard_rx = None;
                // A late answer never opens over About or a pending handoff: it is dropped (next launch asks again).
                if perm::onboard_at_launch(Marker::None, true, p)
                    && !st.about
                    && st.settings.is_none()
                    && !handing_off
                {
                    st.perm = Some(perm::CardState::known(p));
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            Err(_) => st.onboard_rx = None,
        }
    }
    let Some(card) = &mut st.perm else { return };
    let p = ui::pal(&ctx.global_style().visuals);
    let r = egui::Modal::new(egui::Id::unique("perm-card"))
        .frame(crate::about::modal_frame(ctx, p))
        .show(ctx, |ui| perm::card(ui, p, card, false, wayland_backend));
    let choice = r
        .inner
        .or((r.should_close() && !card.busy()).then_some(Choice::Later));
    let Some(c) = choice else { return };
    st.perm = None;
    if let Some(next) = perm::marker_after(c, perm::read_marker()) {
        perm::write_marker(next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_pick_falls_back_when_history_goes_off_on_wayland() {
        assert_eq!(mode_after_save(Mode::Window, false, true), Mode::Rect);
        assert_eq!(mode_after_save(Mode::Window, true, true), Mode::Window);
        assert_eq!(mode_after_save(Mode::Window, false, false), Mode::Window);
        assert_eq!(mode_after_save(Mode::Full, false, true), Mode::Full);
    }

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
