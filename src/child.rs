//! Trusted-executable lookup and short helper runs, shared by the M5 OCR and the M6 recorder (Linux).
use std::ffi::OsStr;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// First trusted executable `name` in `dirs`. Relative entries are skipped.
pub(crate) fn find(
    dirs: impl IntoIterator<Item = PathBuf>,
    name: &str,
    uid: u32,
) -> Option<PathBuf> {
    dirs.into_iter()
        .filter(|d| d.is_absolute())
        .find_map(|d| trusted(&d.join(name), uid))
}

/// The canonical path if it is a regular executable file that nobody else can replace: file, its folder and the
/// folder it was found in (before following symlinks) not group- or world-writable, owned by root or by us.
pub(crate) fn trusted(p: &Path, uid: u32) -> Option<PathBuf> {
    const WRITABLE: u32 = 0o022;
    let found_in = p.parent()?.metadata().ok()?;
    let p = p.canonicalize().ok()?;
    let m = p.metadata().ok()?;
    let parent = p.parent()?.metadata().ok()?;
    (m.is_file()
        && m.mode() & 0o111 != 0
        && [m.mode(), parent.mode(), found_in.mode()]
            .iter()
            .all(|x| x & WRITABLE == 0)
        && (m.uid() == 0 || m.uid() == uid))
        .then_some(p)
}

/// System dirs first, PATH only as a fallback: a `tesseract` in ~/.cargo/bin or a pyenv shim must not win.
pub(crate) fn search_dirs(path: Option<&OsStr>) -> Vec<PathBuf> {
    let fixed = ["/usr/bin", "/usr/local/bin"].map(PathBuf::from);
    fixed
        .into_iter()
        .chain(path.into_iter().flat_map(std::env::split_paths))
        .collect()
}

pub(crate) fn my_uid() -> Option<u32> {
    Some(std::fs::metadata("/proc/self").ok()?.uid())
}

/// Stdout (at most `cap` bytes) of a short helper run with a clean environment, or None if it could not start or
/// did not exit within `timeout` (then it is killed and reaped).
pub(crate) fn capture(mut cmd: Command, cap: usize, timeout: Duration) -> Option<Vec<u8>> {
    let mut child = cmd
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let Some(out) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    std::thread::scope(|s| {
        let reader = s.spawn(move || {
            let mut buf = Vec::new();
            let _ = out.take(cap as u64).read_to_end(&mut buf);
            buf
        });
        let start = Instant::now();
        let exited = loop {
            match child.try_wait() {
                Ok(Some(_)) => break true,
                Ok(None) if start.elapsed() < timeout => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
            }
        };
        // Joined after the exit or kill: the pipe is closed, so the reader ends.
        let buf = reader.join().unwrap_or_default();
        exited.then_some(buf)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn find_rules() {
        let uid = my_uid().unwrap();
        let base = std::env::temp_dir().join(format!("snipfast-ocr-find-{}", std::process::id()));
        let mk = |name: &str| {
            let d = base.join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
            d
        };
        let file = |d: &Path, mode: u32| {
            std::fs::write(d.join("tool"), b"x").unwrap();
            std::fs::set_permissions(d.join("tool"), std::fs::Permissions::from_mode(mode))
                .unwrap();
        };
        let (noexec, dir, good, good2, ww_file, ww_dir) = (
            mk("noexec"),
            mk("dir"),
            mk("good"),
            mk("good2"),
            mk("wwfile"),
            mk("wwdir"),
        );
        file(&noexec, 0o644);
        std::fs::create_dir_all(dir.join("tool")).unwrap(); // a folder named like the tool
        file(&good, 0o755);
        file(&good2, 0o755);
        file(&ww_file, 0o757);
        file(&ww_dir, 0o755);
        std::fs::set_permissions(&ww_dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        let canon = |d: &Path| d.join("tool").canonicalize().unwrap();

        // Skipped: relative entry, folder, non-executable, world-writable file, world-writable parent.
        let skipped = [PathBuf::from("rel"), dir, noexec, ww_file, ww_dir.clone()];
        assert_eq!(find(skipped.clone(), "tool", uid), None);
        // Group-writable file or parent, and a symlink found in a world-writable folder, are skipped too.
        let (gw_file, gw_dir, link_dir) = (mk("gwfile"), mk("gwdir"), mk("link"));
        file(&gw_file, 0o775);
        file(&gw_dir, 0o755);
        std::fs::set_permissions(&gw_dir, std::fs::Permissions::from_mode(0o775)).unwrap();
        std::os::unix::fs::symlink(good.join("tool"), link_dir.join("tool")).unwrap();
        assert_eq!(find([gw_file, gw_dir.clone()], "tool", uid), None);
        assert_eq!(
            find([link_dir.clone(), good.clone()], "tool", uid),
            Some(canon(&good))
        );
        std::fs::set_permissions(&link_dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(find([link_dir.clone()], "tool", uid), None);
        // First executable match wins.
        let all = skipped.into_iter().chain([good.clone(), good2.clone()]);
        assert_eq!(find(all, "tool", uid), Some(canon(&good)));
        // Owner must be root or us (as root, everything we own is root's).
        if uid != 0 {
            assert_eq!(find([good.clone()], "tool", uid + 1), None);
        }
        // No PATH: only the two system dirs, and they are searched first.
        let d = search_dirs(None);
        assert_eq!(
            d,
            [PathBuf::from("/usr/bin"), PathBuf::from("/usr/local/bin")]
        );
        let d = search_dirs(Some(OsStr::new("/a:rel:/b")));
        assert_eq!(
            d[2..],
            [
                PathBuf::from("/a"),
                PathBuf::from("rel"),
                PathBuf::from("/b")
            ]
        );

        for d in [ww_dir, gw_dir, link_dir] {
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn capture_rules() {
        let run = |exe: &str, arg: &str, cap, ms| {
            let mut c = Command::new(exe);
            c.arg(arg);
            let t = Instant::now();
            let r = capture(c, cap, Duration::from_millis(ms));
            (r, t.elapsed())
        };
        // Exits in time: its stdout.
        let (r, _) = run("/bin/echo", "eng", 64, 5000);
        assert_eq!(r.as_deref(), Some(b"eng\n".as_slice()));
        // Never exits: killed at the deadline.
        let (r, took) = run("/bin/sleep", "30", 64, 200);
        assert!(
            r.is_none() && took < Duration::from_secs(3),
            "timeout not enforced"
        );
        // Endless output: capped, the writer gets SIGPIPE.
        let (r, took) = run("/usr/bin/yes", "x", 100, 5000);
        assert!(r.is_some_and(|b| b.len() == 100) && took < Duration::from_secs(3));
        // Cannot start.
        assert!(run("/nonexistent/tool", "x", 64, 200).0.is_none());
    }
}
