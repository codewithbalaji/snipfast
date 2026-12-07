//! `snipfast --daemon` (Linux and Windows): a resident process with a tray icon and a global hotkey. It opens no window of its own after
//! start. A trigger starts SnipFast's own binary as a separate process with fixed args from `action_args` (a snip, a
//! recording picker, the main window or `--settings`), so a dead daemon never takes a running SnipFast down with it.
//! One instance only (lock file, S14).
#[cfg(target_os = "linux")]
use crate::APP_ID;
use crate::app::Spawn;
use crate::{EXIT_DONE, EXIT_UI, Mode, config};
#[cfg(target_os = "linux")]
use std::ffi::OsString;
#[cfg(target_os = "linux")]
use std::fs::{DirBuilder, File, OpenOptions, TryLockError};
#[cfg(target_os = "linux")]
use std::io;
#[cfg(target_os = "linux")]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
#[cfg(target_os = "linux")]
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use self::windows::acquire_lock;
#[cfg(windows)]
pub use self::windows::{allow_foreground, running};
/// A trigger fires only after this much quiet (X11 and Wayland autorepeat keep sending presses while a key is held).
const QUIET: Duration = Duration::from_secs(1);
/// At most this many children that have not exited yet (a snip lingers while it serves the clipboard).
const MAX_LIVE: usize = 3;

/// What a trigger starts. Carries no token, so it may derive `Debug`. `Snip(None, _)` is the per-trigger default mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// A snip in `Mode` (None = `default_mode`) after a delay in seconds (0 = none).
    Snip(Option<Mode>, u32),
    /// The main window.
    Home,
    /// The main window with the Settings card open.
    Settings,
}

/// What the hotkey and the tray's New snip start.
const NEW: Action = Action::Snip(None, 0);

/// Explicit tray modes. Not Window (needs `window_ok` and its privacy note) and not Full (a no-click full-screen capture
/// for any program on the bus, declined by the sentinel: docs/privacy.md). Video is only the Record screen item.
const TRAY_MODES: [Mode; 2] = [Mode::Rect, Mode::Free];
/// The only delays a tray item can start (seconds, each at most 30); never read from config.
const TRAY_DELAYS: [u32; 3] = [3, 5, 10];
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // Windows shows Record greyed; enable it with recording
const RECORD: Action = Action::Snip(Some(Mode::Video), 0);

/// The tray menu as lines (submenu items indented, separators as `--`), checked by a test on each platform.
#[cfg(test)]
const TRAY_MENU: [&str; 14] = [
    "New snip",
    "Snip >",
    "    Rectangle",
    "    Freeform",
    "Delayed snip >",
    "    3 seconds",
    "    5 seconds",
    "    10 seconds",
    "Record screen",
    "--",
    "Open SnipFast",
    "Settings\u{2026}",
    "--",
    "Quit",
];

/// Args for the child of an action: fixed literals, `Mode::as_str()` of a constant or of the default mode, and a delay
/// that only ever comes from `TRAY_DELAYS` (S12, S-TRAY).
fn action_args(a: Action, default: impl Fn() -> Mode) -> Vec<String> {
    match a {
        Action::Snip(m, d) => {
            let mut v = crate::daemon_args(m.unwrap_or_else(default));
            if d > 0 {
                v.extend(["--delay".to_string(), d.to_string()]);
            }
            v
        }
        Action::Home => Vec::new(),
        Action::Settings => vec!["--settings".into()],
    }
}

/// No `Debug` derive on purpose: `Start` carries an activation token (S15).
pub enum Msg {
    Start(Action, Option<String>),
    HotkeyGone(String),
    Quit,
}

// ---- hotkey parsing ----

#[derive(Debug, PartialEq, Clone, Copy)]
enum Key {
    /// `a`-`z` (stored lower case) or `0`-`9`.
    Char(char),
    F(u8),
    Print,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct Hotkey {
    ctrl: bool,
    alt: bool,
    shift: bool,
    sup: bool,
    key: Key,
}

impl Hotkey {
    /// The portal's trigger syntax, modifiers in a fixed order: `CTRL+ALT+SHIFT+LOGO+<keysym name>`.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn portal(&self) -> String {
        let mut s = String::new();
        for (on, name) in [
            (self.ctrl, "CTRL+"),
            (self.alt, "ALT+"),
            (self.shift, "SHIFT+"),
            (self.sup, "LOGO+"),
        ] {
            if on {
                s.push_str(name);
            }
        }
        match self.key {
            Key::Char(c) => s.push(c),
            Key::F(n) => s.push_str(&format!("F{n}")),
            Key::Print => s.push_str("Print"),
        }
        s
    }

    /// The pieces to show on screen, Super (Win on Windows) first: `["Super", "Shift", "S"]`.
    pub fn label_parts(&self) -> Vec<String> {
        let mut v: Vec<String> = [
            (self.sup, if cfg!(windows) { "Win" } else { "Super" }),
            (self.ctrl, "Ctrl"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, n)| n.to_string())
        .collect();
        v.push(match self.key {
            Key::Char(c) => c.to_ascii_uppercase().to_string(),
            Key::F(n) => format!("F{n}"),
            Key::Print => "Print Screen".to_string(),
        });
        v
    }

    /// X11 keysym: Latin-1 letters and digits are their ASCII value.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn keysym(&self) -> u32 {
        match self.key {
            Key::Char(c) => c as u32,
            Key::F(n) => 0xffbe + u32::from(n) - 1,
            Key::Print => 0xff61,
        }
    }

    /// Standard X11 layout: Ctrl = Control, Alt = Mod1, Super = Mod4 (other layouts: not verified).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn x11_mask(&self) -> u16 {
        // ModMask bits: SHIFT 1, CONTROL 4, M1 8, M4 64.
        u16::from(self.shift)
            | u16::from(self.ctrl) << 2
            | u16::from(self.alt) << 3
            | u16::from(self.sup) << 6
    }

    /// RegisterHotKey's (modifiers, virtual-key code). MOD_ALT 1, MOD_CONTROL 2, MOD_SHIFT 4, MOD_WIN 8, MOD_NOREPEAT 0x4000
    /// (a held key sends one WM_HOTKEY). Letters: upper-case ASCII (VK_A..VK_Z); digits: ASCII; F1 = 0x70; Print = VK_SNAPSHOT.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn win_vk(&self) -> (u32, u32) {
        let mods = u32::from(self.alt)
            | u32::from(self.ctrl) << 1
            | u32::from(self.shift) << 2
            | u32::from(self.sup) << 3
            | 0x4000;
        let vk = match self.key {
            Key::Char(c) => u32::from(c.to_ascii_uppercase()),
            Key::F(n) => 0x6F + u32::from(n),
            Key::Print => 0x2C,
        };
        (mods, vk)
    }
}

/// `""` = no hotkey. Error reasons are fixed strings and never contain the input (it is user text; S15).
pub fn parse_hotkey(s: &str) -> Result<Option<Hotkey>, &'static str> {
    if s.trim().is_empty() {
        return Ok(None);
    }
    let (mut ctrl, mut alt, mut shift, mut sup) = (false, false, false, false);
    let mut key: Option<Key> = None;
    for part in s.split('+') {
        if key.is_some() {
            return Err("the key must come last");
        }
        let flag = match part.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" => Some(&mut ctrl),
            "alt" => Some(&mut alt),
            "shift" => Some(&mut shift),
            "super" | "logo" | "win" => Some(&mut sup),
            _ => None,
        };
        if let Some(f) = flag {
            if std::mem::replace(f, true) {
                return Err("a modifier is repeated");
            }
        } else {
            key = Some(parse_key(&part.trim().to_ascii_lowercase())?);
        }
    }
    let Some(key) = key else {
        return Err("no key after the modifiers");
    };
    if matches!(key, Key::Char(_)) && !(ctrl || alt || shift || sup) {
        return Err("a letter or digit needs a modifier");
    }
    Ok(Some(Hotkey {
        ctrl,
        alt,
        shift,
        sup,
        key,
    }))
}

/// What the main window's hint shows for the config value: the daemon's own fallbacks (invalid -> the default),
/// and Ctrl+N (the window's own shortcut) when there is no hotkey.
pub fn hint_parts(hotkey: &str) -> Vec<String> {
    match parse_hotkey(hotkey) {
        Ok(Some(h)) => h.label_parts(),
        Ok(None) => vec!["Ctrl".into(), "N".into()],
        Err(_) => parse_hotkey(config::DEFAULT_HOTKEY)
            .ok()
            .flatten()
            .map(|h| h.label_parts())
            .unwrap_or_default(),
    }
}

fn parse_key(k: &str) -> Result<Key, &'static str> {
    let mut chars = k.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && (c.is_ascii_lowercase() || c.is_ascii_digit())
    {
        return Ok(Key::Char(c));
    }
    if k == "print" {
        return Ok(Key::Print);
    }
    match k.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
        Some(n) if (1..=12).contains(&n) && !k.starts_with("f0") => Ok(Key::F(n)),
        _ => Err("unknown key or modifier"),
    }
}

// ---- debounce ----

/// Quiet period: fire only if nothing arrived for `QUIET`. The caller sets `last = now` on EVERY trigger, fired or not.
pub fn should_fire(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|l| now.duration_since(l) >= QUIET)
}

// ---- single instance (S14) ----

/// `runtime`: `$XDG_RUNTIME_DIR`, already checked by `runtime_dir_ok`. Otherwise the state folder: an absolute
/// `$XDG_STATE_HOME`, else `$HOME/.local/state`, plus `snipfast/daemon.lock`. Never a hard-coded /tmp.
#[cfg(target_os = "linux")]
pub fn lock_path(
    runtime: Option<PathBuf>,
    state: Option<OsString>,
    home: Option<OsString>,
) -> Option<PathBuf> {
    if let Some(r) = runtime {
        return Some(r.join("snipfast-daemon.lock"));
    }
    let base = config::abs(state).or_else(|| config::abs(home).map(|h| h.join(".local/state")))?;
    Some(base.join("snipfast").join("daemon.lock"))
}

#[cfg(target_os = "linux")]
fn my_uid() -> io::Result<u32> {
    Ok(std::fs::metadata("/proc/self")?.uid())
}

/// A folder only we can use: a real directory (the metadata must come from `symlink_metadata`), ours, no group or
/// other write.
#[cfg(target_os = "linux")]
pub(crate) fn private_dir(m: &std::fs::Metadata, uid: u32) -> bool {
    m.file_type().is_dir() && m.uid() == uid && m.mode() & 0o022 == 0
}

/// The runtime dir is used only if it is absolute, a directory, ours and closed to group and others.
#[cfg(target_os = "linux")]
fn runtime_dir_ok(dir: &Path, uid: u32) -> bool {
    dir.is_absolute()
        && std::fs::metadata(dir)
            .is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o077 == 0)
}

/// `Ok(None)` = another daemon holds the lock. The file stays empty and is never read. Opened O_CLOEXEC (the std
/// default), so snips we start do not inherit the lock.
/// `make_dir`: `path` is `<state>/snipfast/daemon.lock`; the folder is created 0700 and must then pass `private_dir`
/// (no chmod, an existing wrong folder is an error).
#[cfg(target_os = "linux")]
pub fn take_lock(path: &Path, make_dir: bool) -> io::Result<Option<File>> {
    if make_dir {
        let dir = path
            .parent()
            .ok_or_else(|| io::Error::other("the lock path has no folder"))?;
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        if !private_dir(&std::fs::symlink_metadata(dir)?, my_uid()?) {
            return Err(io::Error::other(
                "the lock folder is not private (it must be a real folder of yours, not writable by others)",
            ));
        }
    }
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    match f.try_lock() {
        Ok(()) => Ok(Some(f)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// The lock file and whether its folder must be made (the state folder; the runtime dir exists already).
#[cfg(target_os = "linux")]
fn lock_target() -> io::Result<(PathBuf, bool)> {
    let uid = my_uid()?;
    let runtime =
        config::abs(std::env::var_os("XDG_RUNTIME_DIR")).filter(|d| runtime_dir_ok(d, uid));
    let make_dir = runtime.is_none();
    let path = lock_path(
        runtime,
        std::env::var_os("XDG_STATE_HOME"),
        std::env::var_os("HOME"),
    )
    .ok_or_else(|| io::Error::other("no runtime, state or home folder for the lock"))?;
    Ok((path, make_dir))
}

#[cfg(target_os = "linux")]
fn acquire_lock() -> io::Result<Option<File>> {
    let (path, make_dir) = lock_target()?;
    take_lock(&path, make_dir)
}

/// True if another daemon holds the lock now. The probe fd is dropped at once. Any error counts as "not running":
/// the daemon we then start reports the real problem itself.
#[cfg(target_os = "linux")]
pub fn running() -> bool {
    lock_target().is_ok_and(|(p, m)| held(&p, m))
}

#[cfg(target_os = "linux")]
fn held(path: &Path, make_dir: bool) -> bool {
    take_lock(path, make_dir).is_ok_and(|f| f.is_none())
}

// ---- hotkey threads ----

/// Returns after starting a thread that sends `Start(NEW)` on each press, and `HotkeyGone` if it stops (also on a panic).
/// `Ok(())` from the backends means the receiver is gone, so there is nobody to tell.
#[cfg(target_os = "linux")]
fn start_hotkey(hk: Hotkey, tx: mpsc::Sender<Msg>) {
    std::thread::spawn(move || {
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if crate::platform::wayland() {
                pollster::block_on(portal_hotkey(hk, &tx))
            } else {
                x11_hotkey(hk, &tx)
            }
        }));
        let why = match ran {
            Ok(Ok(())) => return,
            Ok(Err(e)) => e,
            Err(_) => "the hotkey thread panicked".to_string(),
        };
        let _ = tx.send(Msg::HotkeyGone(why));
    });
}

/// 1..=4096 bytes, no NUL: the only form of an activation token that goes into a child's environment.
#[cfg(target_os = "linux")]
pub fn valid_token(t: &str) -> Option<String> {
    ((1..=4096).contains(&t.len()) && !t.contains('\0')).then(|| t.to_string())
}

#[cfg(target_os = "linux")]
fn token_from(
    opts: &std::collections::HashMap<String, ashpd::zbus::wire::OwnedVariant>,
) -> Option<String> {
    opts.get("activation_token")
        .and_then(|v| <&str>::try_from(v).ok())
        .and_then(valid_token)
}

/// GNOME and KDE on Wayland: the GlobalShortcuts portal. Returns the reason text when it stops (`Ok` = receiver gone). No error text here
/// carries a token. The `session` and the portal proxy live for the whole call.
#[cfg(target_os = "linux")]
async fn portal_hotkey(hk: Hotkey, tx: &mpsc::Sender<Msg>) -> Result<(), String> {
    use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
    use futures_util::StreamExt;
    let e = |e: ashpd::Error| e.to_string();
    let id = APP_ID
        .parse::<ashpd::AppID>()
        .map_err(|e| format!("portal registry: {e}"))?;
    // First ashpd call on the shared connection, and the app id must match the installed .desktop file.
    ashpd::register_host_app(id)
        .await
        .map_err(|e| format!("portal registry: {e}"))?;
    let gs = GlobalShortcuts::new().await.map_err(e)?; // default connection, never `with_connection`
    let session = gs.create_session(Default::default()).await.map_err(e)?;
    let shortcut =
        NewShortcut::new("snipfast", "Take a screenshot").preferred_trigger(hk.portal().as_str());
    let bound = gs
        .bind_shortcuts(&session, &[shortcut], None, Default::default())
        .await
        .map_err(e)?
        .response()
        .map_err(e)?;
    match bound.shortcuts().iter().find(|s| s.id() == "snipfast") {
        None => return Err("the shortcut was not bound".into()),
        Some(s) => eprintln!("snipfast: hotkey {}", s.trigger_description()),
    }
    let mut acts = gs.receive_activated().await.map_err(e)?;
    while let Some(a) = acts.next().await {
        // Not verified: whether the portal sends `Activated` only to the session owner. This process binds one session.
        if a.shortcut_id() == "snipfast"
            && tx.send(Msg::Start(NEW, token_from(a.options()))).is_err()
        {
            return Ok(());
        }
    }
    Err("session bus connection lost".into()) // a portal restart does NOT end the stream
}

/// The activation token of the tray event being handled, or None. Read only inside a ksni callback (it is meaningless
/// elsewhere), once and with no retry: ksni drives its callbacks and its D-Bus input from one thread, so sleeping here
/// would block the very delivery being waited for (a late token goes to ksni's next event instead). Checked by
/// `valid_token`, never printed or stored. Not verified: whether GNOME's AppIndicator sends one.
#[cfg(target_os = "linux")]
fn tray_token() -> Option<String> {
    ksni::current_xdg_activation_token().and_then(|t| valid_token(&t))
}

/// Tray icon: snips, a delayed snip, Record screen, the main window, Settings and Quit. It only sends a typed `Action`
/// (plus the activation token) to `run_loop`: it never reads the config or writes anything (S-TRAY).
#[cfg(target_os = "linux")]
struct SnipFastTray {
    tx: mpsc::Sender<Msg>,
}

#[cfg(target_os = "linux")]
impl SnipFastTray {
    fn send(&self, a: Action) {
        let _ = self.tx.send(Msg::Start(a, tray_token()));
    }
    fn item(label: impl Into<String>, a: Action) -> ksni::MenuItem<Self> {
        ksni::menu::StandardItem {
            label: label.into(),
            activate: Box::new(move |t: &mut Self| t.send(a)),
            ..Default::default()
        }
        .into()
    }
}

#[cfg(target_os = "linux")]
impl ksni::Tray for SnipFastTray {
    fn id(&self) -> String {
        "snipfast".into()
    }
    fn title(&self) -> String {
        "SnipFast".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        crate::brand::tray_icons()
    }
    /// Left click (where the host calls it; some hosts open the menu instead, whose first item is New snip).
    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(NEW);
    }
    /// Also called at start when no watcher exists yet (`assume_sni_available`). Fixed text; true = keep re-registering.
    fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
        eprintln!("snipfast: no tray host yet; the icon appears when one starts");
        true
    }
    /// Every item here can be clicked over D-Bus at any time, by any program that can reach the tray; `enabled` and
    /// `visible` are not guards and must never gate an action. Every item is safe to fire without the menu shown.
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use crate::home::{delay_label, mode_label};
        let sub = |label: &str, items| {
            ksni::menu::SubMenu {
                label: label.into(),
                submenu: items,
                ..Default::default()
            }
            .into()
        };
        vec![
            Self::item("New snip", NEW),
            sub(
                "Snip",
                TRAY_MODES
                    .map(|m| Self::item(mode_label(m), Action::Snip(Some(m), 0)))
                    .into(),
            ),
            sub(
                "Delayed snip",
                TRAY_DELAYS
                    .map(|d| Self::item(delay_label(d), Action::Snip(None, d)))
                    .into(),
            ),
            Self::item("Record screen", RECORD),
            ksni::MenuItem::Separator,
            Self::item("Open SnipFast", Action::Home),
            Self::item("Settings\u{2026}", Action::Settings),
            ksni::MenuItem::Separator,
            ksni::menu::StandardItem {
                label: "Quit".into(),
                activate: Box::new(|t: &mut Self| {
                    let _ = t.tx.send(Msg::Quit);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

/// The handle is kept for the whole run; whether dropping it removes the icon is not verified. `assume_sni_available`:
/// at login the AppIndicator watcher may not be up yet, so a missing watcher is not an error (the icon appears when it
/// starts). `None` only if the tray service itself could not start (for example no session bus).
#[cfg(target_os = "linux")]
fn start_tray(tx: mpsc::Sender<Msg>) -> Option<ksni::blocking::Handle<SnipFastTray>> {
    use ksni::blocking::TrayMethods;
    match (SnipFastTray { tx }).assume_sni_available(true).spawn() {
        Ok(h) => Some(h),
        Err(_) => {
            eprintln!("snipfast: the tray could not start; hotkey only");
            None
        }
    }
}

/// First keycode whose column 0 (no modifier) is `sym`. `keysyms` is `get_keyboard_mapping` data: `per` entries per
/// keycode, starting at keycode `min`. Other columns (shifted, AltGr) are ignored.
#[cfg(target_os = "linux")]
fn keycode_for(min: u8, per: u8, keysyms: &[u32], sym: u32) -> Option<u8> {
    let per = usize::from(per);
    if per == 0 {
        return None;
    }
    let i = keysyms.chunks(per).position(|c| c[0] == sym)?;
    u8::try_from(usize::from(min) + i).ok()
}

/// X11: grab the key on the root window. One grab per NumLock and CapsLock combination, or a lit lock key would hide
/// the hotkey. Returns the reason text when it stops (`Ok` = receiver gone). If one grab fails, returning drops the connection, which releases
/// the grabs that did succeed.
#[cfg(target_os = "linux")]
fn x11_hotkey(hk: Hotkey, tx: &mpsc::Sender<Msg>) -> Result<(), String> {
    use x11rb::connection::Connection;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::{ConnectionExt, GrabMode, ModMask};
    let (conn, screen) =
        x11rb::connect(None).map_err(|_| "could not connect to the X server".to_string())?;
    let (min, max) = (conn.setup().min_keycode, conn.setup().max_keycode);
    let root = conn.setup().roots[screen].root;
    let map = conn
        .get_keyboard_mapping(min, max - min + 1)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| e.to_string())?;
    let kc = keycode_for(min, map.keysyms_per_keycode, &map.keysyms, hk.keysym())
        .ok_or_else(|| format!("{} is not on this keyboard layout", hk.portal()))?;
    let taken = || format!("{} is taken by another program", hk.portal());
    let (lock, numlock) = (2u16, 16u16); // LOCK (CapsLock) and MOD2 (NumLock on the standard layout)
    for extra in [0, lock, numlock, lock | numlock] {
        // ASYNC for both: SYNC would freeze the keyboard until AllowEvents. owner_events = false: the root window
        // gets the key, nothing else is redirected.
        conn.grab_key(
            false,
            root,
            ModMask::from(hk.x11_mask() | extra),
            kc,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
        )
        .map_err(|_| taken())?
        .check()
        .map_err(|_| taken())?;
    }
    loop {
        if let Event::KeyPress(_) = conn.wait_for_event().map_err(|e| e.to_string())?
            && tx.send(Msg::Start(NEW, None)).is_err()
        {
            return Ok(());
        }
    }
}

// ---- run ----

pub fn run() -> ExitCode {
    let cfg = config::load();
    if let Some(w) = &cfg.warning {
        eprintln!("snipfast: {w}");
    }
    // First, before the portal, the tray or X11: a second daemon must not show a dialog or a second icon.
    let _lock = match acquire_lock() {
        Ok(Some(f)) => f,
        Ok(None) => {
            eprintln!("snipfast: the daemon is already running");
            return ExitCode::from(EXIT_DONE);
        }
        Err(e) => {
            crate::report(&format!("Could not take the daemon lock: {e}"));
            return ExitCode::from(EXIT_UI);
        }
    };
    // Resolved once: after `cargo build` replaces the binary, `current_exe()` would say "(deleted)".
    let exe = match std::env::current_exe() {
        Ok(p) if p.is_file() => p,
        _ => {
            crate::report("Could not find the snipfast binary to start snips with.");
            return ExitCode::from(EXIT_UI);
        }
    };
    let hk = match parse_hotkey(&cfg.hotkey) {
        Ok(h) => h,
        Err(why) => {
            eprintln!(
                "snipfast: hotkey invalid ({why}), using {}",
                config::DEFAULT_HOTKEY
            );
            parse_hotkey(config::DEFAULT_HOTKEY).ok().flatten()
        }
    };
    let (tx, rx) = mpsc::channel::<Msg>();
    #[cfg(target_os = "linux")]
    if let Some(hk) = hk {
        start_hotkey(hk, tx.clone());
    }
    #[cfg(target_os = "linux")]
    let _tray = start_tray(tx.clone()); // held until run() returns
    #[cfg(target_os = "linux")]
    let tray_ok = _tray.is_some();
    #[cfg(windows)]
    let tray_ok = self::windows::start(hk, tx.clone()); // icon, menu and hotkey share one thread's message loop
    drop(tx);
    if hk.is_none() && !tray_ok {
        crate::report("Nothing to run: no hotkey and no tray icon.");
        return ExitCode::from(EXIT_UI);
    }
    let (live, windows) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let code = run_loop(
        &rx,
        !tray_ok,
        (&live, &windows),
        quiet_default_mode,
        |s, win| crate::spawn_exe(&exe, s, Some(if win { &windows } else { &live })),
    );
    ExitCode::from(code)
}

/// `default_mode` for one trigger, read again each time so a config edit applies without a restart (capped, plain
/// file only). Parse errors were printed once at start, so this path is silent and falls back to Rect.
fn quiet_default_mode() -> Mode {
    trigger_mode(config::load_quiet(), crate::platform::wayland())
}

/// Window needs `window_ok`; a Settings change (history off) or a hand edit can leave `default_mode = "window"`
/// behind, and the hotkey must still open something (the capture refuses Window itself).
pub(crate) fn trigger_mode(cfg: Option<config::Config>, wayland: bool) -> Mode {
    match cfg {
        Some(c)
            if c.default_mode != Mode::Window || crate::window_ok(c.clipboard_history, wayland) =>
        {
            c.default_mode
        }
        _ => Mode::Rect,
    }
}

/// The trigger loop. `counts` = (snip children, window children) that have not exited yet (`spawn` increments one,
/// a reaper decrements it); each has its own cap, so an open main window never blocks a hotkey snip. `spawn`'s bool is
/// true for a window child (Home, Settings). All triggers share the quiet period.
/// Returns the exit code: it only gets past the loop when every sender is gone, which is a failure.
fn run_loop(
    rx: &mpsc::Receiver<Msg>,
    tray_failed: bool,
    counts: (&AtomicUsize, &AtomicUsize),
    mode: impl Fn() -> Mode,
    mut spawn: impl FnMut(Spawn, bool) -> Result<(), String>,
) -> u8 {
    let mut last: Option<Instant> = None;
    for msg in rx {
        match msg {
            Msg::Start(action, token) => {
                let now = Instant::now();
                let fire = should_fire(last, now);
                last = Some(now);
                if !fire {
                    continue; // the token is dropped here
                }
                let win = matches!(action, Action::Home | Action::Settings);
                if counts.0.load(SeqCst) >= MAX_LIVE && !win {
                    eprintln!("snipfast: {MAX_LIVE} snips are still running; not starting another");
                    continue;
                }
                if counts.1.load(SeqCst) >= MAX_LIVE && win {
                    eprintln!(
                        "snipfast: {MAX_LIVE} SnipFast windows opened from the tray are still open; not opening another"
                    );
                    continue;
                }
                let s = Spawn {
                    args: action_args(action, &mode),
                    token,
                };
                if let Err(e) = spawn(s, win) {
                    eprintln!("snipfast: {e}");
                }
            }
            Msg::HotkeyGone(why) => {
                eprintln!("snipfast: hotkey off: {why}");
                if tray_failed {
                    return EXIT_UI;
                }
            }
            Msg::Quit => return EXIT_DONE,
        }
    }
    eprintln!("snipfast: hotkey and tray both stopped");
    EXIT_UI
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    use std::os::unix::fs::symlink;

    #[test]
    fn window_falls_back_to_rect_when_not_allowed() {
        let cfg = |mode, history| config::Config {
            default_mode: mode,
            clipboard_history: history,
            ..config::Config::default()
        };
        // Wayland with history off: Window is refused at capture, so the trigger opens Rect.
        assert_eq!(
            trigger_mode(Some(cfg(Mode::Window, false)), true),
            Mode::Rect
        );
        assert_eq!(
            trigger_mode(Some(cfg(Mode::Window, true)), true),
            Mode::Window
        );
        assert_eq!(
            trigger_mode(Some(cfg(Mode::Window, false)), false),
            Mode::Window
        );
        assert_eq!(trigger_mode(Some(cfg(Mode::Full, false)), true), Mode::Full);
        assert_eq!(trigger_mode(None, true), Mode::Rect);
    }

    /// A fresh temp folder, removed again on drop.
    #[cfg(target_os = "linux")]
    struct Tmp(PathBuf);
    #[cfg(target_os = "linux")]
    impl std::ops::Deref for Tmp {
        type Target = PathBuf;
        fn deref(&self) -> &PathBuf {
            &self.0
        }
    }
    #[cfg(target_os = "linux")]
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    #[cfg(target_os = "linux")]
    fn tmp(name: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!(
            "snipfast-daemon-test-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }
    #[cfg(target_os = "linux")]
    fn chmod(p: &Path, mode: u32) {
        std::fs::set_permissions(p, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
    }
    fn hk(s: &str) -> Hotkey {
        parse_hotkey(s).unwrap().unwrap()
    }

    #[test]
    fn hint_parts_follow_the_daemon_rules() {
        let p = |s: &str| hint_parts(s).join("+");
        let sup = if cfg!(windows) { "Win" } else { "Super" };
        assert_eq!(
            p("Super+Shift+S"),
            format!("{sup}+Shift+S"),
            "Super first, then Ctrl, Alt, Shift"
        );
        assert_eq!(p("ctrl+alt+F5"), "Ctrl+Alt+F5");
        assert_eq!(p("print"), "Print Screen");
        assert_eq!(
            p("S"),
            p(config::DEFAULT_HOTKEY),
            "invalid: the default the daemon falls back to"
        );
        assert_eq!(p(""), "Ctrl+N", "no hotkey: the window's own shortcut");
        assert_eq!(p("   "), "Ctrl+N");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn app_id_is_valid() {
        assert!(APP_ID.parse::<ashpd::AppID>().is_ok());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn token_validation() {
        assert_eq!(valid_token("t"), Some("t".to_string()));
        assert_eq!(valid_token(""), None);
        assert_eq!(valid_token("a\0b"), None);
        assert!(valid_token(&"x".repeat(4096)).is_some());
        assert_eq!(valid_token(&"x".repeat(4097)), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn keycode_lookup() {
        // 3 keycodes (min 8), 2 columns each: [a A] [s S] [x s]
        let m = [97, 65, 115, 83, 120, 115];
        assert_eq!(keycode_for(8, 2, &m, 97), Some(8));
        assert_eq!(
            keycode_for(8, 2, &m, 115),
            Some(9),
            "column 0 only: keycode 10 has s in column 1"
        );
        assert_eq!(keycode_for(8, 2, &m, 65), None);
        assert_eq!(keycode_for(8, 2, &m, 1), None);
        assert_eq!(keycode_for(8, 0, &m, 97), None);
        // keycode 255 is the last one that fits; 256 does not overflow
        let mut big = vec![0u32; 2 * 248];
        big[2 * 247] = 7;
        assert_eq!(keycode_for(8, 2, &big, 7), Some(255));
        big.extend([0, 0, 9, 0]);
        assert_eq!(keycode_for(8, 2, &big, 9), None);
    }

    #[test]
    fn hotkey_forms() {
        let h = hk("Super+Shift+S");
        assert_eq!(h.portal(), "SHIFT+LOGO+s");
        assert_eq!(h.x11_mask(), 1 | 64);
        assert_eq!(h.keysym(), 's' as u32);
        let h = hk("ctrl+alt+f9");
        assert_eq!(h.portal(), "CTRL+ALT+F9");
        assert_eq!(h.x11_mask(), 4 | 8);
        assert_eq!(h.keysym(), 0xffc6);
        assert_eq!(hk("Print").portal(), "Print");
        assert_eq!(hk("Print").keysym(), 0xff61);
        assert_eq!(hk("F12").portal(), "F12");
        assert_eq!(hk("Control+Logo+1").portal(), "CTRL+LOGO+1");
        assert_eq!(parse_hotkey(""), Ok(None));
    }

    #[test]
    fn win_vk_codes() {
        let vk = |s: &str| hk(s).win_vk();
        assert_eq!(vk("Ctrl+Shift+Print"), (2 | 4 | 0x4000, 0x2C));
        assert_eq!(vk("Alt+Shift+s"), (1 | 4 | 0x4000, 0x53));
        assert_eq!(vk("Win+Alt+1"), (8 | 1 | 0x4000, 0x31));
        assert_eq!(vk("Ctrl+F1"), (2 | 0x4000, 0x70));
        assert_eq!(vk("F12"), (0x4000, 0x7B));
        assert_eq!(vk("Print"), (0x4000, 0x2C));
    }

    #[test]
    fn default_hotkey_parses() {
        assert!(parse_hotkey(config::DEFAULT_HOTKEY).unwrap().is_some());
    }

    #[test]
    fn win_is_super() {
        assert_eq!(hk("Win+Shift+S"), hk("Super+Shift+S"));
        assert_eq!(hk("win+shift+s"), hk("Logo+Shift+S"));
        assert!(
            parse_hotkey("Win+Super+S").is_err(),
            "the same modifier twice"
        );
    }

    #[test]
    fn hotkey_errors_are_fixed_and_do_not_echo() {
        for bad in [
            "S",
            "Ctrl+",
            "Ctrl+Shift",
            "Ctrl+Ctrl+S",
            "Hyper+S",
            "Win+Win+S",
            "Ctrl+Enter",
            "Ctrl+é",
            "Ctrl+F0",
            "Ctrl+F13",
            "Ctrl+F01",
            "Ctrl+S+A",
            "S+Ctrl",
            "+",
            "Ctrl++S",
            "1",
        ] {
            assert!(parse_hotkey(bad).is_err(), "{bad}");
        }
        let big = format!("Ctrl+{}", "x".repeat(10_000));
        let e = parse_hotkey(&big).unwrap_err();
        assert!(e.len() <= 80 && !e.contains("xxx"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn lock_path_order() {
        let s = |v: &str| Some(OsString::from(v));
        let rt = Some(PathBuf::from("/run/user/1"));
        assert_eq!(
            lock_path(rt, s("/st"), s("/h")),
            Some(PathBuf::from("/run/user/1/snipfast-daemon.lock"))
        );
        assert_eq!(
            lock_path(None, s("/st"), s("/h")),
            Some(PathBuf::from("/st/snipfast/daemon.lock"))
        );
        assert_eq!(
            lock_path(None, s("rel"), s("/h")),
            Some(PathBuf::from("/h/.local/state/snipfast/daemon.lock"))
        );
        assert_eq!(
            lock_path(None, None, s("/h")),
            Some(PathBuf::from("/h/.local/state/snipfast/daemon.lock"))
        );
        assert_eq!(lock_path(None, None, None), None);
        assert_eq!(lock_path(None, s(""), s("rel")), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn private_dir_checks() {
        let uid = my_uid().unwrap();
        let d = tmp("private");
        let meta = |p: &Path| std::fs::symlink_metadata(p).unwrap();
        chmod(&d, 0o700);
        assert!(private_dir(&meta(&d), uid));
        assert!(!private_dir(&meta(&d), uid + 1));
        chmod(&d, 0o755); // readable by others is fine for the state folder
        assert!(private_dir(&meta(&d), uid));
        chmod(&d, 0o777);
        assert!(!private_dir(&meta(&d), uid));
        chmod(&d, 0o770);
        assert!(!private_dir(&meta(&d), uid));
        chmod(&d, 0o707);
        assert!(
            !private_dir(&meta(&d), uid),
            "0o707 has the other-write bit"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn runtime_dir_checks() {
        let uid = my_uid().unwrap();
        let d = tmp("rt");
        chmod(&d, 0o700);
        assert!(runtime_dir_ok(&d, uid));
        assert!(!runtime_dir_ok(&d, uid + 1));
        chmod(&d, 0o750);
        assert!(!runtime_dir_ok(&d, uid));
        chmod(&d, 0o777);
        assert!(!runtime_dir_ok(&d, uid));
        assert!(!runtime_dir_ok(Path::new("relative"), uid));
        assert!(!runtime_dir_ok(&d.join("missing"), uid));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn private_dir_rejects_symlink() {
        let uid = my_uid().unwrap();
        let d = tmp("link");
        let real = d.join("real");
        std::fs::create_dir(&real).unwrap();
        symlink(&real, d.join("l")).unwrap();
        assert!(!private_dir(
            &std::fs::symlink_metadata(d.join("l")).unwrap(),
            uid
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn take_lock_exclusive_and_modes() {
        let d = tmp("lock");
        let p = d.join("snipfast").join("daemon.lock");
        let first = take_lock(&p, true).unwrap();
        assert!(first.is_some());
        assert!(take_lock(&p, true).unwrap().is_none());
        let mode = |p: &Path| std::fs::metadata(p).unwrap().mode() & 0o777;
        assert_eq!(mode(&p), 0o600);
        assert_eq!(mode(p.parent().unwrap()), 0o700);
        assert_eq!(std::fs::metadata(&p).unwrap().len(), 0);
        drop(first);
        assert!(take_lock(&p, true).unwrap().is_some());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn held_while_another_fd_has_the_lock() {
        let p = tmp("held").join("snipfast").join("daemon.lock");
        assert!(!held(&p, true));
        let first = take_lock(&p, true).unwrap();
        assert!(held(&p, true));
        drop(first);
        assert!(!held(&p, true), "the probe must not keep the lock");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn take_lock_refuses_open_or_linked_folder() {
        let d = tmp("badlock");
        let open = d.join("snipfast");
        std::fs::create_dir(&open).unwrap();
        chmod(&open, 0o777);
        assert!(take_lock(&open.join("daemon.lock"), true).is_err());
        assert_eq!(
            std::fs::metadata(&open).unwrap().mode() & 0o777,
            0o777,
            "no chmod"
        );
        let real = d.join("real");
        std::fs::create_dir(&real).unwrap();
        symlink(&real, d.join("linked")).unwrap();
        assert!(take_lock(&d.join("linked").join("daemon.lock"), true).is_err());
    }

    #[test]
    fn quiet_period() {
        let t0 = Instant::now();
        assert!(should_fire(None, t0));
        // A key held for 2 s with a repeat every 40 ms, `last` updated on every event: exactly one fire.
        let (mut last, mut fires) = (None, 0);
        for i in 0..50 {
            let now = t0 + Duration::from_millis(40 * i);
            fires += should_fire(last, now) as u32;
            last = Some(now);
        }
        assert_eq!(fires, 1);
        assert!(should_fire(
            last,
            last.unwrap() + Duration::from_millis(1100)
        ));
        assert!(!should_fire(
            last,
            last.unwrap() + Duration::from_millis(900)
        ));
    }

    /// Runs `msgs` through `run_loop` with `live` snip and `windows` window children already counted. The spawn list has
    /// (args, token, window flag) per child that started.
    type Spawned = Vec<(Vec<String>, Option<String>, bool)>;
    fn run(msgs: Vec<Msg>, live: usize, windows: usize, tray_failed: bool) -> (u8, Spawned) {
        let (tx, rx) = mpsc::channel();
        for m in msgs {
            tx.send(m).unwrap();
        }
        drop(tx);
        let (live, windows) = (AtomicUsize::new(live), AtomicUsize::new(windows));
        let mut spawned = Vec::new();
        let code = run_loop(
            &rx,
            tray_failed,
            (&live, &windows),
            || Mode::Full,
            |s, win| {
                spawned.push((s.args, s.token, win));
                Ok(())
            },
        );
        (code, spawned)
    }
    fn start(a: Action, t: &str) -> Msg {
        Msg::Start(a, Some(t.to_string()))
    }

    #[test]
    fn trigger_loop() {
        let snip = |t: &str| start(NEW, t);
        // The second trigger comes within the quiet period: dropped, and its token goes nowhere.
        let (code, spawned) = run(vec![snip("a"), snip("b")], 0, 0, false);
        assert_eq!(spawned.len(), 1);
        assert_eq!(spawned[0].1.as_deref(), Some("a"));
        assert_eq!(spawned[0].0, crate::daemon_args(Mode::Full));
        assert_eq!(code, EXIT_UI, "all senders gone is a failure");
        // At the cap: nothing starts.
        assert!(run(vec![snip("a")], MAX_LIVE, 0, false).1.is_empty());
        assert_eq!(run(vec![snip("a")], MAX_LIVE - 1, 0, false).1.len(), 1);
        // Exit codes.
        assert_eq!(
            run(vec![Msg::Quit, snip("a")], 0, 0, false),
            (EXIT_DONE, vec![])
        );
        assert_eq!(
            run(vec![Msg::HotkeyGone("x".into()), Msg::Quit], 0, 0, true).0,
            EXIT_UI
        );
        assert_eq!(
            run(vec![Msg::HotkeyGone("x".into()), Msg::Quit], 0, 0, false).0,
            EXIT_DONE
        );
    }

    #[test]
    fn trigger_loop_has_separate_caps_for_snips_and_windows() {
        // Three windows open: a snip still starts; a window does not.
        let (_, s) = run(vec![start(NEW, "a")], 0, MAX_LIVE, false);
        assert_eq!(s.len(), 1);
        assert!(!s[0].2, "a snip is not a window child");
        assert!(
            run(vec![start(Action::Home, "a")], 0, MAX_LIVE, false)
                .1
                .is_empty()
        );
        assert!(
            run(vec![start(Action::Settings, "a")], 0, MAX_LIVE, false)
                .1
                .is_empty()
        );
        // Three snips running: a window still opens, with the window flag and its fixed args.
        let (_, s) = run(vec![start(Action::Settings, "a")], MAX_LIVE, 0, false);
        assert_eq!(
            s,
            [(vec!["--settings".to_string()], Some("a".to_string()), true)]
        );
        let (_, s) = run(vec![start(Action::Home, "a")], MAX_LIVE, 0, false);
        assert_eq!(s, [(vec![], Some("a".to_string()), true)]);
        assert!(run(vec![start(NEW, "a")], MAX_LIVE, 0, false).1.is_empty());
        let (_, s) = run(
            vec![start(Action::Snip(Some(Mode::Video), 0), "a")],
            0,
            MAX_LIVE,
            false,
        );
        assert_eq!(s[0].0, ["--capture", "--mode", "video"]);
        let (_, s) = run(
            vec![start(Action::Snip(Some(Mode::Rect), 5), "a")],
            0,
            0,
            false,
        );
        assert_eq!(s[0].0, ["--capture", "--mode", "rect", "--delay", "5"]);
    }

    #[test]
    fn trigger_loop_debounce_is_shared_across_kinds() {
        let (_, s) = run(
            vec![start(NEW, "a"), start(Action::Settings, "b")],
            0,
            0,
            false,
        );
        assert_eq!(s.len(), 1);
        let (_, s) = run(vec![start(Action::Home, "a"), start(NEW, "b")], 0, 0, false);
        assert_eq!(s.len(), 1);
        assert!(s[0].2);
    }

    #[test]
    fn refused_trigger_passes_no_token() {
        // Debounce: the second token is never spawned.
        let (_, s) = run(vec![start(NEW, "a"), start(NEW, "b")], 0, 0, false);
        assert!(s.iter().all(|c| c.1.as_deref() != Some("b")));
        // Snip cap and window cap: nothing spawns, so no token reaches a child.
        assert!(run(vec![start(NEW, "t")], MAX_LIVE, 0, false).1.is_empty());
        assert!(
            run(vec![start(Action::Home, "t")], 0, MAX_LIVE, false)
                .1
                .is_empty()
        );
    }

    const KINDS: [Action; 7] = [
        NEW,
        Action::Snip(Some(Mode::Rect), 0),
        Action::Snip(Some(Mode::Free), 3),
        Action::Snip(Some(Mode::Free), 10),
        Action::Snip(Some(Mode::Video), 0),
        Action::Home,
        Action::Settings,
    ];

    #[test]
    fn action_args_round_trip() {
        use crate::{Args, Cmd, parse_args};
        let parse = |a: Action, d: Mode| parse_args(action_args(a, || d).into_iter());
        let cap = |mode, delay| {
            Ok(Cmd::Capture(Args {
                mode,
                delay,
                ret: false,
            }))
        };
        assert_eq!(parse(NEW, Mode::Full), cap(Mode::Full, 0));
        for m in TRAY_MODES {
            assert_eq!(parse(Action::Snip(Some(m), 0), Mode::Full), cap(m, 0));
        }
        for d in TRAY_DELAYS {
            assert_eq!(parse(Action::Snip(None, d), Mode::Free), cap(Mode::Free, d));
            for m in TRAY_MODES {
                assert_eq!(parse(Action::Snip(Some(m), d), Mode::Full), cap(m, d));
            }
        }
        assert_eq!(
            parse(Action::Snip(Some(Mode::Video), 0), Mode::Rect),
            cap(Mode::Video, 0)
        );
        assert_eq!(
            parse(Action::Home, Mode::Full),
            Ok(Cmd::Home(Args {
                mode: Mode::Rect,
                delay: 0,
                ret: false
            }))
        );
        assert_eq!(parse(Action::Settings, Mode::Full), Ok(Cmd::Settings));
    }

    #[test]
    fn explicit_actions_never_read_the_default_mode() {
        let mut explicit = vec![Action::Home, Action::Settings, RECORD];
        explicit.extend(TRAY_MODES.map(|m| Action::Snip(Some(m), 0)));
        for a in explicit {
            action_args(a, || panic!("config read"));
        }
    }

    #[test]
    fn new_is_the_hotkey_argv() {
        for m in [
            Mode::Rect,
            Mode::Window,
            Mode::Free,
            Mode::Full,
            Mode::Video,
        ] {
            assert_eq!(action_args(NEW, || m), crate::daemon_args(m));
            assert_eq!(action_args(NEW, || m), ["--capture", "--mode", m.as_str()]);
        }
    }

    #[test]
    fn action_args_exact_token_set() {
        let allowed = [
            "--capture",
            "--mode",
            "--delay",
            "--settings",
            "rect",
            "window",
            "free",
            "full",
            "video",
        ];
        for m in [
            Mode::Rect,
            Mode::Window,
            Mode::Free,
            Mode::Full,
            Mode::Video,
        ] {
            for a in KINDS {
                for t in action_args(a, || m) {
                    let delay = TRAY_DELAYS.iter().any(|d| t == d.to_string());
                    assert!(allowed.contains(&t.as_str()) || delay, "{a:?}: {t}");
                }
            }
        }
        for a in KINDS {
            let v = action_args(a, || Mode::Rect);
            // A token after a flag is a value (mode word or delay); none of them starts with '-'.
            assert!(
                v.iter()
                    .skip(1)
                    .filter(|t| t.starts_with('-'))
                    .all(|t| ["--mode", "--delay"].contains(&t.as_str())),
                "{a:?}"
            );
        }
        assert_eq!(action_args(Action::Settings, || Mode::Full), ["--settings"]);
        assert!(action_args(Action::Home, || Mode::Full).is_empty());
        assert_eq!(
            action_args(RECORD, || Mode::Full),
            ["--capture", "--mode", "video"]
        );
        assert!(TRAY_DELAYS.iter().all(|d| (1..=30).contains(d)));
    }

    #[test]
    fn tray_modes_exclude_window_and_full() {
        assert_eq!(TRAY_MODES, [Mode::Rect, Mode::Free]);
        assert!(!TRAY_MODES.contains(&Mode::Window) && !TRAY_MODES.contains(&Mode::Full));
    }

    /// The menu as `label` lines, submenu items indented, separators as `--`.
    #[cfg(target_os = "linux")]
    fn menu_lines() -> Vec<String> {
        use ksni::{Tray, menu::MenuItem};
        let (tx, _rx) = mpsc::channel();
        let mut out = Vec::new();
        for i in (SnipFastTray { tx }).menu() {
            match i {
                MenuItem::Standard(s) => out.push(s.label),
                MenuItem::SubMenu(m) => {
                    out.push(format!("{} >", m.label));
                    for j in m.submenu {
                        if let MenuItem::Standard(s) = j {
                            out.push(format!("    {}", s.label));
                        }
                    }
                }
                MenuItem::Separator => out.push("--".into()),
                _ => out.push("?".into()),
            }
        }
        out
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn tray_menu_entries() {
        assert_eq!(menu_lines(), TRAY_MENU);
    }
}
