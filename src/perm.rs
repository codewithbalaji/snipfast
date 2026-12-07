//! The screenshot permission card, Linux only. GNOME's portal refuses a silent screenshot from a host app until the
//! permission store holds an entry for the app id. This module is the only code that writes that entry, and only
//! from the Allow and Remove clicks in the card (S-PERM). The onboarding marker only chooses which card is shown
//! (S-MARKER). Nothing here runs from the daemon, a flag, the config or an environment variable.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use ashpd::zbus;
use eframe::egui::{self, RichText, Ui};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::APP_ID;
use crate::ui::{self, Palette};

const STORE: &str = "org.freedesktop.impl.portal.PermissionStore";
const STORE_PATH: &str = "/org/freedesktop/impl/portal/PermissionStore";
const GET_TIMEOUT: Duration = Duration::from_secs(2);
const SPAWN_TIMEOUT: Duration = Duration::from_secs(5);
const GUARD: Duration = Duration::from_millis(500);

pub const OTHER_ID: &str = "GNOME refused the screenshot although SnipFast is allowed. SnipFast is probably running under another app id here (for example from a terminal or a launcher), or the desktop portal failed.";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Perm {
    Yes,
    No,
    Unset,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Marker {
    None,
    Seen,
    Never,
}

#[derive(PartialEq, Eq, Debug)]
pub enum Denied {
    Card { off_earlier: bool },
    Plain(&'static str),
}

/// `Err` holds the D-Bus error name when there was one.
pub fn perm_from(r: Result<Vec<String>, Option<String>>) -> Perm {
    match r {
        Ok(v) => match v.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            ["yes"] => Perm::Yes,
            ["no"] => Perm::No,
            [] | ["ask"] => Perm::Unset,
            _ => Perm::Unknown,
        },
        Err(Some(n)) if n == "org.freedesktop.portal.Error.NotFound" => Perm::Unset,
        Err(_) => Perm::Unknown,
    }
}

/// Exactly `seen` or `never`; anything else is no marker.
pub fn parse_marker(t: &str) -> Marker {
    match t {
        "seen" => Marker::Seen,
        "never" => Marker::Never,
        _ => Marker::None,
    }
}

/// First-run card at Home start. Only for a permission that is really missing (unset or turned off): an unknown
/// answer (no store, timeout) gives no card. Writes nothing: it repeats each launch until a marker exists.
pub fn onboard_at_launch(m: Marker, wayland_session: bool, p: Perm) -> bool {
    m == Marker::None && wayland_session && matches!(p, Perm::Unset | Perm::No)
}

/// `XDG_CURRENT_DESKTOP` is a colon-separated list; true when one entry is GNOME (any case). Only decides whether
/// the card and the Settings row are shown, never a permission-store call.
pub fn is_gnome(desktop: Option<&str>) -> bool {
    desktop.is_some_and(|d| d.split(':').any(|e| e.eq_ignore_ascii_case("gnome")))
}

/// Wayland session on GNOME: the only place the card is offered unasked (first run and the Settings row).
pub fn gnome_wayland() -> bool {
    crate::platform::wayland() && is_gnome(std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref())
}

/// The marker to write after a choice, if it changes. The card has been seen after any choice; `never` stays only
/// until the user clicks Allow (then `seen`). Used by the failure window and the Home card.
pub fn marker_after(c: Choice, m: Marker) -> Option<Marker> {
    match (c, m) {
        (Choice::Never, _) => Some(Marker::Never),
        (Choice::Allowed, Marker::Seen) => None,
        (Choice::Allowed, _) => Some(Marker::Seen),
        (Choice::Later | Choice::Removed, Marker::None) => Some(Marker::Seen),
        (Choice::Later | Choice::Removed, _) => None,
    }
}

/// What a refused silent screenshot shows. A card (with Allow) only when the store says `no` or unset.
pub fn on_denied(m: Marker, flatpak: bool, p: Perm) -> Denied {
    use crate::platform::DENIED;
    match (m, flatpak, p) {
        (_, true, _) => Denied::Plain(DENIED),
        (_, _, Perm::Yes) => Denied::Plain(OTHER_ID),
        (Marker::Never, _, _) => Denied::Plain(DENIED),
        (_, _, Perm::Unknown) => Denied::Plain(DENIED),
        (_, _, p) => Denied::Card {
            off_earlier: p == Perm::No,
        },
    }
}

/// Buttons ignore clicks until 500 ms after they were shown.
pub fn armed(shown: Instant, now: Instant) -> bool {
    now.saturating_duration_since(shown) >= GUARD
}

/// Refuses before any connection under Flatpak (the sandbox must not write the host's store).
fn gate(flatpak: bool) -> Result<(), String> {
    if flatpak {
        Err("Not available inside Flatpak.".into())
    } else {
        Ok(())
    }
}

// ---- permission store (three calls, all literals) --------------------------------------------------------------

/// Click handler of Allow only. One `SetPermission("screenshot", true, "screenshot", APP_ID, ["yes"])`.
fn allow() -> Result<(), String> {
    gate(crate::platform::flatpak())?;
    pollster::block_on(async {
        let conn = zbus::Connection::session()
            .await
            .map_err(|_| STORE_ERR.to_string())?;
        conn.call_method(
            Some(STORE),
            STORE_PATH,
            Some(STORE),
            "SetPermission",
            &("screenshot", true, "screenshot", APP_ID, vec!["yes"]),
        )
        .await
        .map(drop)
        .map_err(|_| STORE_ERR.to_string())
    })
}

/// Click handler of Remove only. One `DeletePermission("screenshot", "screenshot", APP_ID)`.
fn remove() -> Result<(), String> {
    gate(crate::platform::flatpak())?;
    pollster::block_on(async {
        let conn = zbus::Connection::session()
            .await
            .map_err(|_| STORE_ERR.to_string())?;
        conn.call_method(
            Some(STORE),
            STORE_PATH,
            Some(STORE),
            "DeletePermission",
            &("screenshot", "screenshot", APP_ID),
        )
        .await
        .map(drop)
        .map_err(|_| STORE_ERR.to_string())
    })
}

/// The only read: `GetPermission("screenshot", "screenshot", APP_ID)`. Never blocks longer than 2 s; the worker
/// may stay blocked until exit if the store hangs (harmless).
pub fn get_async() -> mpsc::Receiver<Perm> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (itx, irx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = itx.send(pollster::block_on(read_store()));
        });
        let _ = tx.send(irx.recv_timeout(GET_TIMEOUT).unwrap_or(Perm::Unknown));
    });
    rx
}

pub fn get() -> Perm {
    get_async().recv().unwrap_or(Perm::Unknown)
}

async fn read_store() -> Perm {
    let r = async {
        let conn = zbus::Connection::session().await.map_err(|_| None)?;
        let reply = conn
            .call_method(
                Some(STORE),
                STORE_PATH,
                Some(STORE),
                "GetPermission",
                &("screenshot", "screenshot", APP_ID),
            )
            .await
            .map_err(|e| match e {
                zbus::Error::MethodError(n, ..) => Some(n.to_string()),
                _ => None,
            })?;
        reply.body().deserialize::<Vec<String>>().map_err(|_| None)
    }
    .await;
    perm_from(r)
}

// ---- onboarding marker (S-MARKER) ------------------------------------------------------------------------------

fn marker_path_in(state: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    Some(crate::record::snip_state_dir(state, home)?.join("onboarding"))
}

fn marker_path() -> Option<PathBuf> {
    marker_path_in(std::env::var_os("XDG_STATE_HOME"), std::env::var_os("HOME"))
}

fn read_marker_at(p: &std::path::Path) -> Marker {
    crate::record::read_private(p, 8, |t| {
        matches!(parse_marker(t), Marker::Seen | Marker::Never).then(|| t.to_string())
    })
    .map_or(Marker::None, |t| parse_marker(&t))
}

pub fn read_marker() -> Marker {
    marker_path().map_or(Marker::None, |p| read_marker_at(&p))
}

/// Failure goes to stderr once; the card then simply shows again next time.
pub fn write_marker(m: Marker) {
    let text = match m {
        Marker::Seen => "seen",
        Marker::Never => "never",
        Marker::None => return,
    };
    if let Some(p) = marker_path()
        && let Err(e) = crate::record::write_private(&p, text)
    {
        eprintln!("snipfast: could not save the onboarding choice: {e}");
    }
}

// ---- the card --------------------------------------------------------------------------------------------------

pub const CARD_W: f32 = 480.0;
/// Start height of the failure window; it then follows the card.
const FAILURE_H: f32 = 320.0;

const CONSENT: [&str; 3] = [
    "Allow SnipFast to take screenshots without GNOME asking. It only captures when you start a snip.",
    "This covers anything that runs as io.github.codewithbalaji.SnipFast, including the Flatpak.",
    "It stays until you remove it, also after you uninstall SnipFast: Settings > Screenshot permission > Manage… > Remove.",
];

const STORE_ERR: &str = "Could not reach the permission store.";
const TIMEOUT_ERR: &str = "The permission store did not answer.";

const STORE_CALL: &str = "gdbus call --session --dest org.freedesktop.impl.portal.PermissionStore --object-path /org/freedesktop/impl/portal/PermissionStore --method org.freedesktop.impl.portal.PermissionStore";

fn grant_cmd() -> String {
    format!("{STORE_CALL}.SetPermission screenshot true screenshot {APP_ID} \"['yes']\"")
}

fn revoke_cmd() -> String {
    format!("{STORE_CALL}.DeletePermission screenshot screenshot {APP_ID}")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    Allowed,
    Later,
    Never,
    Removed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Act {
    Allow,
    Remove,
}

/// Which buttons are on the card; a change re-arms the click guard.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Buttons {
    allow: bool,
    remove: bool,
    never: bool,
    busy: bool,
}

pub struct CardState {
    /// `None` while the read is still running.
    perm: Option<Perm>,
    get_rx: Option<mpsc::Receiver<Perm>>,
    busy: Option<(Act, mpsc::Receiver<Result<(), String>>)>,
    err: Option<String>,
    /// When the current set of buttons was first painted.
    shown: Option<Instant>,
    set: Option<Buttons>,
}

impl CardState {
    /// The failure path and Home start already know the answer.
    pub fn known(p: Perm) -> Self {
        CardState {
            perm: Some(p),
            get_rx: None,
            busy: None,
            err: None,
            shown: None,
            set: None,
        }
    }

    /// From the Settings row: reads the store (one `GetPermission`) while the card is open.
    pub fn checking() -> Self {
        CardState {
            perm: None,
            get_rx: Some(get_async()),
            ..Self::known(Perm::Unknown)
        }
    }

    /// Allow or Remove is running: the card must not close, or the result would be lost.
    pub fn busy(&self) -> bool {
        self.busy.is_some()
    }

    /// True when the buttons may be clicked: `GUARD` after they were last (re)drawn.
    fn touch(&mut self, now: Instant, set: Buttons) -> bool {
        if self.set != Some(set) {
            self.set = Some(set);
            self.shown = Some(now);
        }
        self.shown.is_some_and(|t| armed(t, now))
    }
}

/// Only an `Ok` from the store call becomes a choice; an error keeps the card open.
fn settle(act: Act, res: Result<(), String>) -> Result<Choice, String> {
    res.map(|()| match act {
        Act::Allow => Choice::Allowed,
        Act::Remove => Choice::Removed,
    })
}

/// True when the window is on the native Wayland backend. An XWayland window could be clicked by any X11 client
/// (XTest), so Allow and Remove are hidden there and only the commands are shown.
pub fn wayland_backend(frame: &eframe::Frame) -> bool {
    matches!(
        frame.window_handle().map(|h| h.as_raw()),
        Ok(RawWindowHandle::Wayland(_))
    )
}

fn spawn(act: Act, st: &mut CardState) {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (itx, irx) = mpsc::channel();
        std::thread::spawn(move || {
            // The only two callers of allow() and remove().
            let _ = itx.send(match act {
                Act::Allow => allow(),
                Act::Remove => remove(),
            });
        });
        // A late answer is harmless: both calls are idempotent.
        let _ = tx.send(
            irx.recv_timeout(SPAWN_TIMEOUT)
                .unwrap_or_else(|_| Err(TIMEOUT_ERR.to_string())),
        );
    });
    st.err = None;
    st.busy = Some((act, rx));
}

/// The card contents (the caller supplies the frame). `failure`: opened by a refused snip, so Allow says "Allow and
/// snip" and "Don't ask again" is offered. Esc and closing the window are `Later`, handled by the caller.
pub fn card(
    ui: &mut Ui,
    p: &Palette,
    st: &mut CardState,
    failure: bool,
    wayland_backend: bool,
) -> Option<Choice> {
    let ctx = ui.ctx().clone();
    if let Some(rx) = &st.get_rx
        && let Ok(v) = rx.try_recv()
    {
        st.perm = Some(v);
        st.get_rx = None;
    }
    let polled = match &st.busy {
        Some((act, rx)) => match rx.try_recv() {
            Ok(r) => Some((*act, r)),
            Err(mpsc::TryRecvError::Disconnected) => Some((
                *act,
                Err("The permission call stopped unexpectedly.".into()),
            )),
            Err(mpsc::TryRecvError::Empty) => None,
        },
        None => None,
    };
    if let Some((act, res)) = polled {
        st.busy = None;
        match settle(act, res) {
            Ok(c) => return Some(c),
            Err(e) => st.err = Some(e),
        }
    }
    let mut choice = None;
    ui.set_width(CARD_W);
    ui.spacing_mut().item_spacing.y = 8.0;
    crate::about::semibold(ui, "Screenshot permission", p);
    for line in CONSENT {
        ui.label(line);
    }
    if st.perm == Some(Perm::No) {
        ui.label("You turned this off earlier.");
    }
    let status = match st.perm {
        None => "Checking...",
        Some(Perm::Yes) => "Allowed",
        Some(Perm::No) => "Turned off",
        Some(Perm::Unset) => "Not set",
        Some(Perm::Unknown) => "Unknown",
    };
    ui.label(format!("Status: {status}"));
    if !wayland_backend {
        // XWayland windows can be clicked by any X11 client, so the buttons are not offered there.
        ui.label(
            RichText::new("This window is not on the Wayland backend, so it cannot change the permission. Use the commands below.")
                .color(p.text_dim),
        );
    }
    if let Some(e) = &st.err {
        ui.label(RichText::new(format!("{e} Use the commands below.")).color(p.accent));
    }
    ui.add_space(6.0);
    let known = st.perm;
    let set = Buttons {
        allow: wayland_backend && known.is_some_and(|k| k != Perm::Yes),
        remove: wayland_backend && matches!(known, Some(Perm::Yes | Perm::No)),
        never: failure,
        busy: st.busy.is_some(),
    };
    let on = st.touch(Instant::now(), set) && !set.busy;
    ui.horizontal(|ui| {
        ui.add_enabled_ui(on, |ui| {
            if set.allow {
                let label = if failure { "Allow and snip" } else { "Allow" };
                if ui::icon_text_button(ui, ui::CHECKMARK, None, label, "Allow screenshots")
                    .clicked()
                {
                    spawn(Act::Allow, st);
                }
            }
            if set.remove
                && ui::icon_text_button(ui, ui::ERASER, None, "Remove", "Remove the permission")
                    .clicked()
            {
                spawn(Act::Remove, st);
            }
            if ui::icon_text_button(ui, ui::DISMISS, None, "Later", "Close (Esc)").clicked() {
                choice = Some(Choice::Later);
            }
            if set.never {
                let r = ui.add(
                    egui::Label::new(
                        RichText::new("Don't ask again")
                            .color(p.text_dim)
                            .underline(),
                    )
                    .sense(egui::Sense::click()),
                );
                if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    choice = Some(Choice::Never);
                }
            }
        });
        if set.busy {
            ui.label(RichText::new("Saving...").color(p.text_dim));
        }
    });
    // Below the buttons, so opening it never moves a button under the pointer. Open by force when the buttons are
    // hidden or a store call failed: the commands are then the only way.
    let force = (!wayland_backend || st.err.is_some()).then_some(true);
    egui::CollapsingHeader::new("Manual commands (gdbus)")
        .id_salt("perm-cmds")
        .open(force)
        .show(ui, |ui| {
            for (what, cmd) in [("Allow:", grant_cmd()), ("Remove:", revoke_cmd())] {
                ui.label(RichText::new(what).color(p.text_dim));
                command_row(ui, &cmd);
            }
        });
    if !on || st.get_rx.is_some() || set.busy {
        ctx.request_repaint_after(Duration::from_millis(50));
    }
    choice
}

/// One command on one monospace line (scrolls sideways, all of it selectable) and a Copy button.
fn command_row(ui: &mut Ui, cmd: &str) {
    ui.horizontal(|ui| {
        egui::ScrollArea::horizontal()
            .id_salt(cmd.len())
            .max_width(CARD_W - 40.0)
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(RichText::new(cmd).monospace().size(12.0))
                        .wrap_mode(egui::TextWrapMode::Extend),
                );
            });
        if ui::icon_button(ui, ui::COPY, "Copy the command").clicked() {
            ui.ctx().copy_text(cmd.to_string());
        }
    });
}

// ---- the window for a refused snip -----------------------------------------------------------------------------

/// A snip was refused. Shows plain text, or the card in its own window. True = the user allowed it: snip again,
/// in a new process (the caller). At most once by construction: after an Ok write the store says `yes`, so a second
/// refusal reads back `yes` and `on_denied` gives plain text without Allow.
pub fn after_denied() -> bool {
    let m = read_marker();
    let p = get();
    match on_denied(m, crate::platform::flatpak(), p) {
        Denied::Plain(text) => {
            crate::report(text);
            false
        }
        Denied::Card { .. } => match failure_window(p) {
            // The window could not open: nothing was seen, so no marker; say it as text.
            None => {
                crate::report(crate::platform::DENIED);
                false
            }
            Some(c) => {
                if let Some(next) = marker_after(c, m) {
                    write_marker(next);
                }
                c == Choice::Allowed
            }
        },
    }
}

/// `None` when the window could not be opened.
fn failure_window(p: Perm) -> Option<Choice> {
    use std::{cell::Cell, rc::Rc};
    let out = Rc::new(Cell::new(Choice::Later));
    let (out2, mut st, mut installed) = (out.clone(), CardState::known(p), false);
    let mut height = FAILURE_H;
    let viewport = egui::ViewportBuilder::default()
        .with_title("SnipFast")
        .with_app_id(APP_ID)
        .with_icon(crate::brand::window_icon())
        .with_inner_size([CARD_W + 40.0, FAILURE_H])
        .with_resizable(false);
    let res = eframe::run_ui_native(
        "snipfast",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        move |ui, frame| {
            let ctx = ui.ctx().clone();
            if !std::mem::replace(&mut installed, true) {
                ui::install(&ctx);
            }
            let pal = ui::pal(ui.visuals());
            let backend = wayland_backend(frame);
            let mut content_h = 0.0;
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(pal.flyout)
                        .inner_margin(egui::Margin::same(20)),
                )
                .show(ui, |ui| {
                    if let Some(c) = card(ui, pal, &mut st, true, backend) {
                        out2.set(c);
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    content_h = ui.min_rect().height();
                });
            // Fit the window to the card (fonts, the open command section, an error line).
            let want = (content_h + 40.0).ceil().max(FAILURE_H);
            if (want - height).abs() > 1.0 {
                height = want;
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                    CARD_W + 40.0,
                    want,
                )));
            }
            // While Allow or Remove runs the window stays: its result must reach the card.
            if st.busy() {
                if ctx.input(|i| i.viewport().close_requested()) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                }
            } else if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        },
    );
    match res {
        Ok(()) => Some(out.get()),
        Err(e) => {
            eprintln!("snipfast: could not show the permission window: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn s(v: &[&str]) -> Result<Vec<String>, Option<String>> {
        Ok(v.iter().map(|x| x.to_string()).collect())
    }

    #[test]
    fn perm_from_maps_replies() {
        assert_eq!(perm_from(s(&["yes"])), Perm::Yes);
        assert_eq!(perm_from(s(&["no"])), Perm::No);
        assert_eq!(perm_from(s(&[])), Perm::Unset);
        assert_eq!(perm_from(s(&["ask"])), Perm::Unset);
        assert_eq!(perm_from(s(&["yes", "no"])), Perm::Unknown);
        assert_eq!(perm_from(s(&["maybe"])), Perm::Unknown);
        let nf = "org.freedesktop.portal.Error.NotFound".to_string();
        assert_eq!(perm_from(Err(Some(nf))), Perm::Unset);
        assert_eq!(perm_from(Err(Some("x.y.Other".into()))), Perm::Unknown);
        assert_eq!(perm_from(Err(None)), Perm::Unknown);
    }

    #[test]
    fn parse_marker_exact_words() {
        assert_eq!(parse_marker("seen"), Marker::Seen);
        assert_eq!(parse_marker("never"), Marker::Never);
        for bad in ["", "seen\n", "SEEN", "neverx", " seen", "123456789"] {
            assert_eq!(parse_marker(bad), Marker::None, "{bad:?}");
        }
    }

    #[test]
    fn marker_path_uses_the_state_folder() {
        let o = |t: &str| Some(OsString::from(t));
        assert_eq!(
            marker_path_in(o("/st"), None),
            Some("/st/snipfast/onboarding".into())
        );
        assert_eq!(
            marker_path_in(None, o("/h")),
            Some("/h/.local/state/snipfast/onboarding".into())
        );
        assert_eq!(marker_path_in(o("rel"), None), None);
    }

    #[test]
    fn marker_round_trip_private() {
        let base = std::env::temp_dir().join(format!("snipfast-perm-{}-m", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let p = base.join("snipfast").join("onboarding");
        let mode = |q: &std::path::Path| {
            std::fs::symlink_metadata(q).unwrap().permissions().mode() & 0o777
        };
        assert_eq!(read_marker_at(&p), Marker::None);
        crate::record::write_private(&p, "seen").unwrap();
        assert_eq!((mode(&p), mode(p.parent().unwrap())), (0o600, 0o700));
        assert_eq!(read_marker_at(&p), Marker::Seen);
        crate::record::write_private(&p, "never").unwrap();
        assert_eq!(read_marker_at(&p), Marker::Never);
        // Readable by others: ignored and deleted.
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(read_marker_at(&p), Marker::None);
        assert!(!p.exists());
        // Garbage, too long, trailing newline: ignored and deleted.
        for bad in [&b"garbage"[..], b"seenseenseen", b"seen\n", b""] {
            std::fs::write(&p, bad).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(read_marker_at(&p), Marker::None);
            assert!(!p.exists());
        }
        // A symlink is refused and its target is left alone.
        let target = base.join("target");
        std::fs::write(&target, "never").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&target, &p).unwrap();
        assert_eq!(read_marker_at(&p), Marker::None);
        assert!(target.exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn onboard_at_launch_table() {
        use Marker::*;
        use Perm::*;
        for m in [Marker::None, Seen, Never] {
            for w in [false, true] {
                for p in [Yes, No, Unset, Unknown] {
                    let want = m == Marker::None && w && matches!(p, No | Unset);
                    assert_eq!(onboard_at_launch(m, w, p), want, "{m:?} {w} {p:?}");
                }
            }
        }
        assert!(!onboard_at_launch(Marker::None, true, Unknown));
    }

    #[test]
    fn gnome_desktop_list() {
        assert!(is_gnome(Some("GNOME")));
        assert!(is_gnome(Some("ubuntu:GNOME")));
        assert!(is_gnome(Some("X-Cinnamon:gnome")));
        for no in [
            None,
            Some(""),
            Some("KDE"),
            Some("GNOME-Flashback"),
            Some("xgnome"),
        ] {
            assert!(!is_gnome(no), "{no:?}");
        }
    }

    #[test]
    fn marker_after_table() {
        use Choice::*;
        use Marker::{Never as MN, None as M0, Seen as MS};
        assert_eq!(marker_after(Never, M0), Some(MN));
        assert_eq!(marker_after(Never, MS), Some(MN));
        assert_eq!(marker_after(Allowed, M0), Some(MS));
        assert_eq!(marker_after(Allowed, MN), Some(MS));
        assert_eq!(marker_after(Allowed, MS), None);
        for c in [Later, Removed] {
            assert_eq!(marker_after(c, M0), Some(MS));
            assert_eq!(marker_after(c, MS), None);
            assert_eq!(marker_after(c, MN), None); // Later never undoes "don't ask again"
        }
    }

    #[test]
    fn on_denied_table() {
        use crate::platform::DENIED;
        use Marker::*;
        use Perm::*;
        let card = |off_earlier| Denied::Card { off_earlier };
        // Flatpak: always plain.
        for m in [Marker::None, Seen, Never] {
            for p in [Yes, No, Unset, Unknown] {
                assert_eq!(on_denied(m, true, p), Denied::Plain(DENIED));
            }
        }
        // Granted but refused: another app id or a portal failure, never Allow again.
        for m in [Marker::None, Seen, Never] {
            assert_eq!(on_denied(m, false, Yes), Denied::Plain(OTHER_ID));
        }
        // Don't ask again.
        for p in [No, Unset, Unknown] {
            assert_eq!(on_denied(Never, false, p), Denied::Plain(DENIED));
        }
        // Unknown (timeout or error) never offers Allow on the failure path.
        for m in [Marker::None, Seen] {
            assert_eq!(on_denied(m, false, Unknown), Denied::Plain(DENIED));
        }
        for m in [Marker::None, Seen] {
            assert_eq!(on_denied(m, false, Unset), card(false));
            assert_eq!(on_denied(m, false, No), card(true));
        }
    }

    #[test]
    fn gate_refuses_flatpak() {
        assert!(gate(true).is_err());
        assert!(gate(false).is_ok());
    }

    #[test]
    fn armed_after_500ms() {
        let t = Instant::now();
        assert!(!armed(t, t));
        assert!(!armed(t, t + Duration::from_millis(499)));
        assert!(armed(t, t + Duration::from_millis(500)));
        assert!(!armed(t + Duration::from_secs(1), t)); // clock going back: not armed
    }

    #[test]
    fn settle_makes_a_choice_only_from_ok() {
        assert_eq!(settle(Act::Allow, Ok(())), Ok(Choice::Allowed));
        assert_eq!(settle(Act::Remove, Ok(())), Ok(Choice::Removed));
        assert_eq!(settle(Act::Allow, Err("boom".into())), Err("boom".into()));
        assert!(settle(Act::Remove, Err("x".into())).is_err());
    }

    #[test]
    fn click_guard_rearms_when_the_buttons_change() {
        let b = |allow| Buttons {
            allow,
            remove: false,
            never: false,
            busy: false,
        };
        let t = Instant::now();
        let ms = Duration::from_millis;
        let mut st = CardState::known(Perm::Unset);
        assert!(!st.touch(t, b(false))); // first painted frame
        assert!(!st.touch(t + ms(499), b(false)));
        assert!(st.touch(t + ms(500), b(false)));
        // The status arrives and Allow appears: guard starts again.
        assert!(!st.touch(t + ms(600), b(true)));
        assert!(!st.touch(t + ms(1099), b(true)));
        assert!(st.touch(t + ms(1100), b(true)));
    }

    #[test]
    fn commands_name_only_our_entry() {
        let (g, r) = (grant_cmd(), revoke_cmd());
        assert!(
            g.contains(&format!(" screenshot {APP_ID} \"['yes']\"")) && g.contains("SetPermission")
        );
        assert!(r.ends_with(&format!("DeletePermission screenshot screenshot {APP_ID}")));
        let consent = CONSENT.join(" ");
        for must in [APP_ID, "including the Flatpak", "uninstall", "Remove"] {
            assert!(consent.contains(must), "consent text lost {must:?}");
        }
    }
}
