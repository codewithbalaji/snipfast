//! The screenshot permission card, Linux only. GNOME's portal refuses a silent screenshot from a host app until the
//! permission store holds an entry for the app id. This module is the only code that writes that entry, and only
//! from the Allow and Remove clicks in the card (S-PERM). The onboarding marker only chooses which card is shown
//! (S-MARKER). Nothing here runs from the daemon, a flag, the config or an environment variable.
#![allow(dead_code)] // the card and callers arrive in the next commits

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use ashpd::zbus;

use crate::APP_ID;

const STORE: &str = "org.freedesktop.impl.portal.PermissionStore";
const STORE_PATH: &str = "/org/freedesktop/impl/portal/PermissionStore";
const GET_TIMEOUT: Duration = Duration::from_secs(2);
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

/// First-run card at Home start. Writes nothing: it repeats each launch until a marker exists.
pub fn onboard_at_launch(m: Marker, wayland_session: bool, p: Perm) -> bool {
    m == Marker::None && wayland_session && p != Perm::Yes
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
        Err("Not available inside Flatpak. Use the command shown in the card.".into())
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
            .map_err(|e| e.to_string())?;
        conn.call_method(
            Some(STORE),
            STORE_PATH,
            Some(STORE),
            "SetPermission",
            &("screenshot", true, "screenshot", APP_ID, vec!["yes"]),
        )
        .await
        .map(drop)
        .map_err(|e| e.to_string())
    })
}

/// Click handler of Remove only. One `DeletePermission("screenshot", "screenshot", APP_ID)`.
fn remove() -> Result<(), String> {
    gate(crate::platform::flatpak())?;
    pollster::block_on(async {
        let conn = zbus::Connection::session()
            .await
            .map_err(|e| e.to_string())?;
        conn.call_method(
            Some(STORE),
            STORE_PATH,
            Some(STORE),
            "DeletePermission",
            &("screenshot", "screenshot", APP_ID),
        )
        .await
        .map(drop)
        .map_err(|e| e.to_string())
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
                    let want = m == Marker::None && w && p != Yes;
                    assert_eq!(onboard_at_launch(m, w, p), want, "{m:?} {w} {p:?}");
                }
            }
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
}
