//! The About card (name, version, one line, two buttons, author link) and its keyboard-shortcuts panel. The two
//! pages share one modal slot: closing the panel goes back to the card. State lives in egui's temp data, so the
//! callers (home, editor) only keep the "open" flag. The links open in the web browser through the system opener
//! (user-initiated, fixed URLs); SnipFast itself still has no network code.
use crate::ui::{self, Palette, pal};
use eframe::egui::{
    self, Color32, Context, CursorIcon, Frame, Id, Margin, Modal, Pos2, Rect, RichText, Sense,
    Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, pos2, vec2,
};
#[cfg(target_os = "linux")]
use std::ffi::OsString;

const SOURCE_URL: &str = env!("CARGO_PKG_REPOSITORY");
const AUTHOR_URL: &str = "https://github.com/codewithbalaji";
const TAGLINE: &str = "A small, offline screenshot tool: snip, annotate, copy text, record.";
const ICON_PX: f32 = 48.0;
const CARD_W: f32 = 440.0;

/// Keys and what they do, only what the code handles: home/editor (`consume_key`, `Event::Copy`) and the overlay.
const SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+N", "New snip (main window and editor)"),
    ("Ctrl+S", "Save the snip (editor)"),
    ("Ctrl+C", "Copy the snip (editor)"),
    ("Ctrl+Z", "Undo (editor)"),
    ("Ctrl+Y / Ctrl+Shift+Z", "Redo (editor)"),
    ("Enter", "Apply the crop"),
    ("Esc", "Cancel the crop"),
    ("Esc", "Cancel the selection (capture overlay)"),
];
/// Only the Linux daemon registers a hotkey.
const HOTKEY_ROW: &str = "Snip from anywhere (daemon hotkey)";

fn id_shortcuts() -> Id {
    Id::unique("about-shortcuts-page")
}
fn id_copied() -> Id {
    Id::unique("about-link-copied")
}

/// Shows the About dialog while `*open`. `open` is cleared when it is closed (X, Esc or a click outside).
/// `hotkey` is the `hotkey` setting ("Super+Shift+S"; empty = none), listed on the shortcuts page on Linux.
pub fn show(ctx: &Context, open: &mut bool, hotkey: &str) {
    if !*open {
        return;
    }
    let p = pal(&ctx.global_style().visuals);
    let on_shortcuts = ctx
        .data(|d| d.get_temp::<bool>(id_shortcuts()))
        .unwrap_or(false);
    let frame = modal_frame(ctx, p);
    if on_shortcuts {
        let r = Modal::new(Id::unique("about-shortcuts"))
            .frame(frame)
            .show(ctx, |ui| shortcuts_page(ui, p, hotkey));
        if r.should_close() {
            ctx.data_mut(|d| d.insert_temp(id_shortcuts(), false));
        }
        return;
    }
    let r = Modal::new(Id::unique("about"))
        .frame(frame)
        .show(ctx, |ui| card(ui, p));
    match r.inner {
        Some(Click::Shortcuts) => ctx.data_mut(|d| {
            d.insert_temp(id_shortcuts(), true);
        }),
        Some(Click::Link(url)) => open_link(ctx, url),
        None => {}
    }
    if r.should_close() {
        *open = false;
        ctx.data_mut(|d| d.insert_temp(id_copied(), false));
    }
}

/// The card frame, shared with the permission card.
pub(crate) fn modal_frame(ctx: &Context, p: &Palette) -> Frame {
    Frame::new()
        .fill(p.flyout)
        .stroke(Stroke::new(1.0, p.flyout_border))
        .corner_radius(ui::PILL_RADIUS)
        .inner_margin(Margin::same(20))
        .shadow(ctx.global_style().visuals.popup_shadow)
}

enum Click {
    Shortcuts,
    Link(&'static str),
}

/// The brand icon as an egui texture, loaded once per context.
fn texture(ctx: &Context) -> TextureHandle {
    let id = Id::unique("about-brand-texture");
    if let Some(t) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return t;
    }
    let i = crate::brand::window_icon();
    let img =
        egui::ColorImage::from_rgba_unmultiplied([i.width as usize, i.height as usize], &i.rgba);
    let t = ctx.load_texture("snipfast-brand", img, TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, t.clone()));
    t
}

/// A subtle X at the top right of a card, over whatever is there. Returns true when clicked.
fn close_button(ui: &mut Ui, top_right: Pos2) -> bool {
    let rect = Rect::from_min_size(
        pos2(top_right.x - 38.0, top_right.y - 6.0),
        vec2(38.0, 32.0),
    );
    // A child ui: `put` would pull the parent's cursor back up to the button's bottom.
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    ui::icon_button(&mut child, ui::DISMISS, "Close (Esc)").clicked()
}

fn card(ui: &mut Ui, p: &Palette) -> Option<Click> {
    ui.set_width(CARD_W);
    let mut click = None;
    let top_right = pos2(ui.cursor().left() + CARD_W, ui.cursor().top());
    let top = ui.cursor().min;
    // Text beside the icon: a child ui of fixed width, so the tagline wraps and the row grows with it.
    let text_x = top.x + ICON_PX + 12.0;
    let text_rect =
        Rect::from_min_max(pos2(text_x, top.y), pos2(top_right.x - 44.0, f32::INFINITY));
    let text = ui.scope_builder(egui::UiBuilder::new().max_rect(text_rect), |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        semibold(ui, concat!("SnipFast ", env!("CARGO_PKG_VERSION")), p);
        ui.label(RichText::new(TAGLINE).color(p.text_dim));
    });
    egui::Image::new(&texture(ui.ctx()))
        .fit_to_exact_size(vec2(ICON_PX, ICON_PX))
        .paint_at(ui, Rect::from_min_size(top, vec2(ICON_PX, ICON_PX)));
    let bottom = text.response.rect.bottom().max(top.y + ICON_PX);
    ui.allocate_space(vec2(1.0, (bottom - ui.cursor().top()).max(0.0)));
    if close_button(ui, top_right) {
        ui.close();
    }
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        if ui::icon_text_button_with(
            ui,
            draw_keyboard,
            None,
            "Keyboard shortcuts",
            "List the keyboard shortcuts",
        )
        .clicked()
        {
            click = Some(Click::Shortcuts);
        }
        if ui::icon_text_button_with(
            ui,
            draw_code,
            None,
            "Source code",
            "Open the project on GitHub",
        )
        .clicked()
        {
            click = Some(Click::Link(SOURCE_URL));
        }
    });
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let (r, _) = ui.allocate_exact_size(vec2(18.0, 14.0), Sense::hover());
        draw_heart(ui.painter(), r.center() - vec2(2.0, 0.0), p.accent);
        ui.label(RichText::new("Built with love by ").color(p.text_dim));
        let author = ui
            .add(egui::Label::new(RichText::new("Balaji D").color(p.accent)).sense(Sense::click()))
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Open the author's GitHub page");
        if author.clicked() {
            click = Some(Click::Link(AUTHOR_URL));
        }
        if ui
            .ctx()
            .data(|d| d.get_temp::<bool>(id_copied()))
            .unwrap_or(false)
        {
            ui.label(RichText::new("   Link copied").color(p.text_dim));
        }
    });
    click
}

fn shortcuts_page(ui: &mut Ui, p: &Palette, hotkey: &str) {
    ui.set_width(CARD_W);
    let top_right = pos2(ui.cursor().left() + CARD_W, ui.cursor().top());
    semibold(ui, "Keyboard shortcuts", p);
    if close_button(ui, top_right) {
        ui.close();
    }
    ui.add_space(10.0);
    // Linux only (the daemon registers it). `hint_keys` gives Ctrl+N (already listed) when there is no hotkey.
    let parts = crate::home::hint_keys(hotkey);
    let hotkey = (cfg!(target_os = "linux") && parts != ["Ctrl", "N"])
        .then(|| (parts.join("+"), HOTKEY_ROW))
        .into_iter();
    egui::Grid::new("about-shortcut-grid")
        .num_columns(2)
        .spacing([18.0, 8.0])
        .show(ui, |ui| {
            let rows = SHORTCUTS
                .iter()
                .map(|(k, a)| (k.to_string(), *a))
                .chain(hotkey);
            for (keys, action) in rows {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    for (i, alt) in keys.split(" / ").enumerate() {
                        if i > 0 {
                            ui.label(RichText::new("or").color(p.text_dim));
                        }
                        for (j, k) in alt.split('+').enumerate() {
                            if j > 0 {
                                ui.label(RichText::new("+").color(p.text_dim));
                            }
                            keycap(ui, p, k);
                        }
                    }
                });
                ui.label(RichText::new(action).color(p.text_dim));
                ui.end_row();
            }
        });
}

/// Title text in fake semibold (egui has no bold face; the same trick as `ui::hint`).
pub(crate) fn semibold(ui: &mut Ui, text: &str, p: &Palette) {
    let r = ui.label(RichText::new(text).size(19.0).color(p.text));
    ui.painter().text(
        r.rect.min + vec2(0.6, 0.0),
        egui::Align2::LEFT_TOP,
        text,
        egui::FontId::proportional(19.0),
        p.text,
    );
}

fn keycap(ui: &mut Ui, p: &Palette, key: &str) {
    Frame::new()
        .fill(p.btn)
        .stroke(Stroke::new(1.0, p.btn_border))
        .corner_radius(ui::RADIUS)
        .inner_margin(Margin::symmetric(6, 1))
        .show(ui, |ui| ui.label(RichText::new(key).size(13.0)));
}

fn draw_keyboard(p: &egui::Painter, c: Pos2, col: Color32) {
    let s = Stroke::new(1.3, col);
    p.rect_stroke(
        Rect::from_center_size(c, vec2(16.0, 11.0)),
        2,
        s,
        StrokeKind::Inside,
    );
    for (dx, dy) in [
        (-4.0, -2.0),
        (0.0, -2.0),
        (4.0, -2.0),
        (-4.0, 0.5),
        (0.0, 0.5),
        (4.0, 0.5),
    ] {
        p.circle_filled(c + vec2(dx, dy), 0.8, col);
    }
    p.line_segment([c + vec2(-3.5, 3.0), c + vec2(3.5, 3.0)], s);
}

/// The font has no heart: two circles and a triangle.
fn draw_heart(p: &egui::Painter, c: Pos2, col: Color32) {
    for dx in [-3.0, 3.0] {
        p.circle_filled(c + vec2(dx, -1.8), 3.4, col);
    }
    p.add(egui::Shape::convex_polygon(
        vec![
            c + vec2(-6.2, -0.6),
            c + vec2(6.2, -0.6),
            c + vec2(0.0, 6.0),
        ],
        col,
        Stroke::NONE,
    ));
}

fn draw_code(p: &egui::Painter, c: Pos2, col: Color32) {
    let s = Stroke::new(1.5, col);
    p.line_segment([c + vec2(-3.0, -4.5), c + vec2(-7.0, 0.0)], s);
    p.line_segment([c + vec2(-7.0, 0.0), c + vec2(-3.0, 4.5)], s);
    p.line_segment([c + vec2(3.0, -4.5), c + vec2(7.0, 0.0)], s);
    p.line_segment([c + vec2(7.0, 0.0), c + vec2(3.0, 4.5)], s);
    p.line_segment([c + vec2(1.5, -5.5), c + vec2(-1.5, 5.5)], s);
}

// ---- opening the links -------------------------------------------------------------------------------------

/// True when the URL goes to the clipboard instead: the opener did not start, or (Linux) it exited with an error.
fn should_copy(started: bool, exit_ok: bool) -> bool {
    !started || !exit_ok
}

fn copy_link(ctx: &Context, url: &str) {
    ctx.copy_text(url.to_string());
    ctx.data_mut(|d| d.insert_temp(id_copied(), true));
    ctx.request_repaint();
}

/// What `xdg-open` gets to see (everything else is dropped): the session it needs to reach the browser. `get` is
/// `std::env::var_os`, a parameter so the list can be tested.
#[cfg(target_os = "linux")]
fn opener_env(get: impl Fn(&str) -> Option<OsString>) -> Vec<(&'static str, OsString)> {
    // PATH is ours, not the caller's: xdg-open is a shell script that runs sed, grep, gio, ... from the system dirs.
    let mut env = vec![("PATH", OsString::from("/usr/local/bin:/usr/bin:/bin"))];
    for k in [
        "HOME",                     // ~/.config/mimeapps.list: the default browser
        "DISPLAY",                  // X11 session (also XWayland)
        "WAYLAND_DISPLAY",          // Wayland session
        "XAUTHORITY",               // X11 cookie when it is not ~/.Xauthority
        "XDG_RUNTIME_DIR",          // the session bus socket and the Wayland socket live here
        "DBUS_SESSION_BUS_ADDRESS", // gio/portals ask the desktop to open the URL
        "XDG_CURRENT_DESKTOP",      // xdg-open picks its desktop-specific opener from this
        "XDG_SESSION_TYPE",         // x11 or wayland, read by some openers
    ] {
        if let Some(v) = get(k) {
            env.push((k, v));
        }
    }
    env
}

/// Starts the system opener on a fixed URL (never a shell, never user text) and reaps it on a thread; if it cannot
/// start or fails, the URL is copied instead.
fn open_link(ctx: &Context, url: &'static str) {
    #[cfg(target_os = "linux")]
    let spawned = {
        use crate::child;
        use std::process::{Command, Stdio};
        let exe = child::my_uid().and_then(|uid| {
            child::find(
                child::search_dirs(std::env::var_os("PATH").as_deref()),
                "xdg-open",
                uid,
            )
        });
        exe.and_then(|exe| {
            Command::new(exe)
                .arg(url)
                .env_clear()
                .envs(opener_env(|k| std::env::var_os(k)))
                .current_dir("/")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok()
        })
    };
    #[cfg(windows)]
    let spawned = {
        use std::process::{Command, Stdio};
        // explorer.exe by full path (no PATH or current-folder search); it opens a URL with the default browser.
        std::env::var_os("SystemRoot").and_then(|root| {
            Command::new(std::path::Path::new(&root).join("explorer.exe"))
                .arg(url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok()
        })
    };
    let Some(mut child) = spawned else {
        return copy_link(ctx, url);
    };
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        // explorer.exe reports 1 even when it worked, so only xdg-open's exit status counts.
        let exit_ok = child.wait().is_ok_and(|s| s.success()) || cfg!(windows);
        if should_copy(true, exit_ok) {
            copy_link(&ctx, url);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_fixed_https_github() {
        assert!(
            SOURCE_URL.starts_with("https://github.com/codewithbalaji/"),
            "{SOURCE_URL}"
        );
        assert_eq!(AUTHOR_URL, "https://github.com/codewithbalaji");
        for u in [SOURCE_URL, AUTHOR_URL] {
            assert!(
                u.is_ascii() && !u.contains(char::is_whitespace) && !u.contains(['?', '#', '@'])
            );
        }
    }

    #[test]
    fn copies_the_link_unless_the_opener_worked() {
        assert!(!should_copy(true, true));
        assert!(should_copy(false, true), "opener missing or not started");
        assert!(should_copy(true, false), "opener failed");
        assert!(should_copy(false, false));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn opener_env_is_an_allowlist_with_our_own_path() {
        let host = |k: &str| Some(OsString::from(format!("host-{k}")));
        let env = opener_env(host);
        let get = |k: &str| env.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone());
        assert_eq!(get("PATH"), Some("/usr/local/bin:/usr/bin:/bin".into()));
        assert_eq!(get("DISPLAY"), Some("host-DISPLAY".into()));
        assert!(
            env.len() == 9 && get("LD_PRELOAD").is_none() && get("XDG_ACTIVATION_TOKEN").is_none()
        );
        // unset variables are not passed as empty ones
        assert_eq!(opener_env(|_| None).len(), 1);
    }
}
