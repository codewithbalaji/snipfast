//! The Windows side of `--daemon`: one thread owns the hidden tray window (tray-icon), its menu (muda) and the global
//! hotkey (`RegisterHotKey`), and runs their message loop. It never reads the config, never attaches a console and only
//! sends a typed `Action` to `run_loop`. The window procs that run on this thread are tray-icon's and muda's: messages
//! SENT to their windows run inside `GetMessageW`, never through our loop. A program on this desktop at our integrity
//! level (or higher) can send forged ones and crash the daemon or corrupt its memory (accepted, docs/privacy.md). Programs at a lower
//! integrity level are blocked by UIPI (not tested).
use super::{Action, Hotkey, Msg, NEW, TRAY_DELAYS, TRAY_MODES};
use crate::{brand, config, home};
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

/// MSG (winuser.h) on x64: 48 bytes, align 8; the offsets are checked by a test.
#[repr(C)]
#[derive(Default)]
struct WinMsg {
    hwnd: isize,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt: [i32; 2],
}

#[link(name = "user32")]
unsafe extern "system" {
    safe fn RegisterHotKey(hwnd: isize, id: i32, modifiers: u32, vk: u32) -> i32;
    // Safe to declare: it only fills `msg`. The sent messages it runs are the module doc's accepted risk.
    safe fn GetMessageW(msg: &mut WinMsg, hwnd: isize, min: u32, max: u32) -> i32;
    unsafe fn DispatchMessageW(msg: &WinMsg) -> isize;
    safe fn AllowSetForegroundWindow(process_id: u32) -> i32;
}

const WM_HOTKEY: u32 = 0x0312;
const HOTKEY_ID: usize = 1;

// ---- single instance ----

/// `%LOCALAPPDATA%\snipfast\daemon.lock`: per user, not roaming. Relies on the default profile ACL, which is not
/// checked: another account with write access there could hold the lock, and this daemon would then exit 0 as if one
/// were running.
/// shortcut: no owner/ACL check like Linux `private_dir`; add one if a shared or changed profile ACL is reported.
fn lock_path() -> io::Result<PathBuf> {
    let base = config::abs(std::env::var_os("LOCALAPPDATA"))
        .ok_or_else(|| io::Error::other("no LOCALAPPDATA folder for the lock"))?;
    Ok(base.join("snipfast").join("daemon.lock"))
}

/// `Ok(None)` = another daemon holds the lock. The file stays empty and is never read. Std opens it non-inheritable,
/// so snips we start do not hold the lock.
fn take_lock(path: &Path) -> io::Result<Option<File>> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("the lock path has no folder"))?;
    std::fs::create_dir_all(dir)?;
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    match f.try_lock() {
        Ok(()) => Ok(Some(f)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

pub(super) fn acquire_lock() -> io::Result<Option<File>> {
    take_lock(&lock_path()?)
}

/// True if another daemon holds the lock now. The probe handle is dropped at once. Any error counts as "not running":
/// the daemon we then start reports the real problem itself.
pub fn running() -> bool {
    lock_path().is_ok_and(|p| take_lock(&p).is_ok_and(|f| f.is_none()))
}

/// The hotkey or tray click gave the caller the foreground right; pass it to the child so its window may come to the
/// front. Failure only means the window opens behind others.
pub fn allow_foreground(pid: u32) {
    let _ = AllowSetForegroundWindow(pid);
}

// ---- tray ----

type Table = Vec<(MenuId, Action)>;

/// The tray menu: same order and labels as the Linux one, Record screen greyed. The table maps each item to its action;
/// Quit is separate.
/// S-TRAY: every item can be fired by a forged WM_COMMAND, disabled or not (muda does not check `enabled`), so an item
/// may only send a typed Action that is safe to fire without the menu. Only `PredefinedMenuItem::separator()` is
/// allowed: other predefined items (Copy, Paste, Undo...) send keys into the foreground app.
fn menu() -> Option<(Menu, Table, MenuId)> {
    let mut table = Vec::new();
    let mut item = |label: &str, a: Action| {
        let i = MenuItem::new(label, true, None);
        table.push((i.id().clone(), a));
        i
    };
    let new = item("New snip", NEW);
    let snip = Submenu::new("Snip", true);
    for m in TRAY_MODES {
        snip.append(&item(home::mode_label(m), Action::Snip(Some(m), 0)))
            .ok()?;
    }
    let delayed = Submenu::new("Delayed snip", true);
    for d in TRAY_DELAYS {
        delayed
            .append(&item(&home::delay_label(d), Action::Snip(None, d)))
            .ok()?;
    }
    let open = item("Open SnipFast", Action::Home);
    let settings = item("Settings\u{2026}", Action::Settings);
    let record = MenuItem::new("Record screen", false, None); // not in the table: nothing to start until WIN-4
    let quit = MenuItem::new("Quit", true, None);
    let menu = Menu::new();
    menu.append_items(&[
        &new,
        &snip,
        &delayed,
        &record,
        &PredefinedMenuItem::separator(),
        &open,
        &settings,
        &PredefinedMenuItem::separator(),
        &quit,
    ])
    .ok()?;
    Some((menu, table, quit.id().clone()))
}

/// The tooltip (the shell cuts it at 127 UTF-16 units). `taken`: the hotkey could not be registered.
fn tip(label: Option<&str>, taken: bool) -> String {
    match (label, taken) {
        (Some(l), true) => format!("SnipFast: hotkey off, {l} is taken by another program"),
        (Some(l), false) => format!("SnipFast ({l})"),
        (None, _) => "SnipFast".into(),
    }
}

/// Starts the thread and waits until the tray icon is built. True if there is a tray icon. The hotkey is registered
/// after that; if it fails the thread sends `HotkeyGone` and shows it in the tooltip.
pub(super) fn start(hk: Option<Hotkey>, tx: mpsc::Sender<Msg>) -> bool {
    let (ready_tx, ready_rx) = mpsc::channel();
    std::thread::spawn(move || run_thread(hk, tx, ready_tx));
    ready_rx.recv().unwrap_or(false)
}

fn run_thread(hk: Option<Hotkey>, tx: mpsc::Sender<Msg>, ready: mpsc::Sender<bool>) {
    let label = hk.map(|h| h.label_parts().join("+"));
    let built = menu().and_then(|(menu, table, quit)| {
        let img = brand::tray_icon_rgba();
        let icon = Icon::from_rgba(img.as_raw().clone(), img.width(), img.height()).ok()?;
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_icon(icon)
            .with_tooltip(tip(label.as_deref(), false))
            .with_menu_on_left_click(false)
            .build()
            .ok()?;
        Some((tray, table, quit))
    });
    let (mut tray, table, quit) = match built {
        Some((t, table, quit)) => (Some(t), table, quit),
        None => {
            eprintln!("snipfast: the tray could not start; hotkey only");
            (None, Vec::new(), MenuId::default())
        }
    };
    let _ = ready.send(tray.is_some());
    let mut hotkey_on = false;
    if let (Some(h), Some(l)) = (hk, &label) {
        let (mods, vk) = h.win_vk();
        if RegisterHotKey(0, HOTKEY_ID as i32, mods, vk) == 0 {
            if let Some(t) = &tray {
                let _ = t.set_tooltip(Some(tip(Some(l), true)));
            }
            let _ = tx.send(Msg::HotkeyGone(format!("{l} is taken by another program")));
        } else {
            hotkey_on = true;
        }
    }
    if tray.is_none() && !hotkey_on {
        return;
    }
    let mut msg = WinMsg::default();
    while GetMessageW(&mut msg, 0, 0, 0) > 0 {
        if msg.hwnd == 0 {
            if msg.message == WM_HOTKEY
                && msg.wparam == HOTKEY_ID
                && tx.send(Msg::Start(NEW, None)).is_err()
            {
                return;
            }
            continue; // thread messages are never dispatched
        }
        // tray-icon and muda only ever *send* WM_DESTROY, 201 (muda theme) and 6003/6004/6006 (tray-icon updates),
        // which carry pointers; a posted copy is forged, so drop it. Also dropped: WM_NCDESTROY 0x82 (tears down muda's
        // subclass) and WM_UAHDRAWMENU/WM_UAHDRAWMENUITEM 0x91/0x92 (muda reads their lparam as a pointer).
        // shortcut: ids of tray-icon 0.28 / muda 0.22; recheck them on every update of either crate.
        if matches!(
            msg.message,
            0x0002 | 0x0082 | 0x0091 | 0x0092 | 201 | 6003 | 6004 | 6006
        ) {
            continue;
        }
        // SAFETY: msg came from GetMessageW on this thread and its window is on this thread (tray-icon's hidden window,
        // or a system IME window). Posted copies of tray-icon's and muda's pointer messages are dropped above, except
        // while the tray menu is open (its modal loop dispatches them). A program at our integrity level can crash the
        // daemon either way (accepted, docs/privacy.md).
        unsafe { DispatchMessageW(&msg) };
        while let Ok(e) = TrayIconEvent::receiver().try_recv() {
            // `_`: the enum is non_exhaustive; only a left click's release starts a snip.
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
                && tx.send(Msg::Start(NEW, None)).is_err()
            {
                return;
            }
        }
        while let Ok(e) = MenuEvent::receiver().try_recv() {
            if e.id == quit {
                drop(tray.take()); // NIM_DELETE: the icon goes at once
                let _ = tx.send(Msg::Quit);
                return;
            }
            if let Some((_, a)) = table.iter().find(|(id, _)| *id == e.id)
                && tx.send(Msg::Start(*a, None)).is_err()
            {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::{TRAY_MENU, parse_hotkey};
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    fn win_msg_is_the_msg_layout() {
        assert_eq!((size_of::<WinMsg>(), align_of::<WinMsg>()), (48, 8));
        assert_eq!(offset_of!(WinMsg, message), 8);
        assert_eq!(offset_of!(WinMsg, wparam), 16);
        assert_eq!(offset_of!(WinMsg, lparam), 24);
        assert_eq!(offset_of!(WinMsg, time), 32);
        assert_eq!(offset_of!(WinMsg, pt), 36);
    }

    #[test]
    fn lock_is_exclusive() {
        let p = std::env::temp_dir()
            .join(format!("snipfast-daemon-test-{}", std::process::id()))
            .join("snipfast")
            .join("daemon.lock");
        let first = take_lock(&p).unwrap();
        assert!(first.is_some());
        assert!(take_lock(&p).unwrap().is_none());
        assert_eq!(std::fs::metadata(&p).unwrap().len(), 0);
        drop(first);
        assert!(
            take_lock(&p).unwrap().is_some(),
            "the probe must not keep the lock"
        );
        let _ = std::fs::remove_dir_all(p.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn menu_matches_linux() {
        use tray_icon::menu::MenuItemKind;
        let (menu, table, quit) = menu().unwrap();
        let mut lines = Vec::new();
        let mut ids = Vec::new();
        for i in menu.items() {
            match i {
                MenuItemKind::MenuItem(m) => {
                    lines.push(m.text());
                    ids.push((m.text(), m.id().clone(), m.is_enabled()));
                }
                MenuItemKind::Submenu(s) => {
                    lines.push(format!("{} >", s.text()));
                    for j in s.items() {
                        if let MenuItemKind::MenuItem(m) = j {
                            lines.push(format!("    {}", m.text()));
                        }
                    }
                }
                MenuItemKind::Predefined(p) => {
                    assert!(p.text().is_empty(), "only separator() is allowed");
                    lines.push("--".into());
                }
                _ => lines.push("?".into()),
            }
        }
        assert_eq!(lines, TRAY_MENU);
        let record = ids.iter().find(|i| i.0 == "Record screen").unwrap();
        assert!(!record.2, "Record screen is greyed");
        assert!(table.iter().all(|(id, _)| *id != record.1 && *id != quit));
        let actions: Vec<Action> = table.iter().map(|t| t.1).collect();
        assert_eq!(
            actions,
            [
                NEW,
                Action::Snip(Some(crate::Mode::Rect), 0),
                Action::Snip(Some(crate::Mode::Free), 0),
                Action::Snip(None, 3),
                Action::Snip(None, 5),
                Action::Snip(None, 10),
                Action::Home,
                Action::Settings,
            ]
        );
        assert!(!actions.contains(&crate::daemon::RECORD));
    }

    #[test]
    fn tooltip_fits() {
        let l = parse_hotkey("Win+Ctrl+Alt+Shift+Print")
            .unwrap()
            .unwrap()
            .label_parts()
            .join("+");
        for s in [tip(Some(&l), true), tip(Some(&l), false), tip(None, false)] {
            assert!(s.encode_utf16().count() < 127, "{s}");
        }
    }
}
