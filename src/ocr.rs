//! Text lines from a snip (M5), read by the system `tesseract` CLI on Linux (Windows: not yet).
//! Recognised text is never printed, logged or sliced by byte index (S15). The image goes through a pipe: no temp
//! files. Tesseract's stderr is never read.
use crate::shot::PxRect;
use image::RgbaImage;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

/// One recognised line in base-image px. No `Debug`: it holds the user's text.
pub struct Line {
    pub text: String,
    pub rect: PxRect,
}

/// Largest image (w*h) we will run on: 4K dense text took 34 s and 175 MB.
pub const MAX_PX: u64 = 3840 * 2160;

pub const TOO_BIG: &str = "Too large for text detection; crop it first";

pub fn too_big(w: u32, h: u32) -> bool {
    u64::from(w) * u64::from(h) > MAX_PX
}

/// Cancel handle of one run. `cancel()` also kills the tesseract child at once (no waiting for the watchdog).
#[derive(Default)]
pub struct Job {
    cancelled: AtomicBool,
    #[cfg(target_os = "linux")]
    child: std::sync::Mutex<Option<std::process::Child>>,
}

impl Job {
    pub fn cancel(&self) {
        self.cancelled.store(true, SeqCst);
        #[cfg(target_os = "linux")]
        if let Some(c) = self.slot().as_mut() {
            let _ = c.kill();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(SeqCst)
    }

    #[cfg(target_os = "linux")]
    fn slot(&self) -> std::sync::MutexGuard<'_, Option<std::process::Child>> {
        self.child.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Lines of `img` in reading order, rects in base px (`origin` = where `img` sits in the base).
pub fn recognize(img: &RgbaImage, origin: [u32; 2], job: &Job) -> Result<Vec<Line>, String> {
    if too_big(img.width(), img.height()) {
        return Err(TOO_BIG.into());
    }
    read(img, origin, job)
}

#[cfg(not(target_os = "linux"))]
fn read(_: &RgbaImage, _: [u32; 2], _: &Job) -> Result<Vec<Line>, String> {
    Err("Text recognition is not available on Windows yet".into())
}

#[cfg(target_os = "linux")]
use linux::read;

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use image::{RgbImage, imageops};
    use std::ffi::OsStr;
    use std::io::{Read, Write};
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    const MIN_SIDE: u32 = 16;
    /// 2x when w*h <= 1 MP: 8 px text read 38/120 words at 1x and 120/120 at 2x.
    const UPSCALE_BELOW: u64 = 1_000_000;
    /// Words below this are dropped; every word under 60 in the spike was wrong anyway.
    const MIN_CONF: f32 = 60.0;
    const TIMEOUT: Duration = Duration::from_secs(60);
    /// The TSV of a dense 4K image was 215 KB.
    const MAX_OUT: usize = 4 << 20;
    const INSTALL: &str = "Install tesseract-ocr to read text (sudo apt install tesseract-ocr)";
    /// The `--list-langs` probe: a broken install must not hang the worker for good.
    const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
    const PROBE_MAX: usize = 64 << 10;
    const CANCELLED: &str = "Text detection cancelled";
    const HEADER: &str = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext";

    pub fn read(img: &RgbaImage, origin: [u32; 2], job: &Job) -> Result<Vec<Line>, String> {
        if job.is_cancelled() {
            return Err(CANCELLED.into());
        }
        let (w, h) = img.dimensions();
        if w.min(h) < MIN_SIDE {
            return Ok(vec![]);
        }
        let scale = if u64::from(w) * u64::from(h) <= UPSCALE_BELOW {
            2
        } else {
            1
        };
        // Composite onto white first, then resize: resizing RGBA mixes the transparent cut-away pixels into the edges.
        let mut rgb = on_white(img);
        invert_if_dark(&mut rgb);
        if scale > 1 {
            rgb = imageops::resize(&rgb, w * scale, h * scale, imageops::FilterType::Triangle);
        }
        let tsv = run_with(&rgb, job, TIMEOUT)?;
        Ok(parse_tsv(&tsv, MIN_CONF)?
            .into_iter()
            .filter(|(t, _)| keep(t))
            .filter_map(|(text, r)| {
                Some(Line {
                    rect: to_base(r, scale, w, h, origin)?,
                    text,
                })
            })
            .collect())
    }

    fn on_white(img: &RgbaImage) -> RgbImage {
        RgbImage::from_fn(img.width(), img.height(), |x, y| {
            let [r, g, b, a] = img.get_pixel(x, y).0.map(u32::from);
            image::Rgb([r, g, b].map(|c| ((c * a + 255 * (255 - a) + 127) / 255) as u8))
        })
    }

    /// Dark themes: tesseract reads light-on-dark only on its second, inverted try (+40-60% time, measured), so
    /// hand it dark-on-light directly. Mean of all channels below mid-grey counts as dark.
    fn invert_if_dark(rgb: &mut RgbImage) {
        let sum: u64 = rgb.as_raw().iter().map(|&b| u64::from(b)).sum();
        if sum / rgb.as_raw().len().max(1) as u64 <= 127 {
            imageops::invert(rgb);
        }
    }

    /// Drops lines with no letter or digit (noise such as "-" or "|").
    fn keep(text: &str) -> bool {
        text.chars().any(char::is_alphanumeric)
    }

    /// `r` = [left, top, right, bottom] in scaled px -> base px: floor/ceil, clamp to w x h, then add `origin`.
    fn to_base(r: [i32; 4], scale: u32, w: u32, h: u32, origin: [u32; 2]) -> Option<PxRect> {
        let s = scale as i32;
        let cl = |v: i32, max: u32| v.clamp(0, max as i32) as u32;
        let (l, t) = (cl(r[0].div_euclid(s), w), cl(r[1].div_euclid(s), h));
        let (rt, b) = (
            cl(r[2].saturating_add(s - 1).div_euclid(s), w),
            cl(r[3].saturating_add(s - 1).div_euclid(s), h),
        );
        (rt > l && b > t).then(|| PxRect {
            x: origin[0] + l,
            y: origin[1] + t,
            w: rt - l,
            h: b - t,
        })
    }

    /// Line (level 4) boxes with their words (level 5, conf >= `min_conf`), in tesseract's reading order.
    fn parse_tsv(tsv: &str, min_conf: f32) -> Result<Vec<(String, [i32; 4])>, String> {
        let mut rows = tsv.lines();
        if rows.next() != Some(HEADER) {
            return Err("Text detection failed (unexpected output)".into());
        }
        let mut lines: Vec<([i32; 4], [i32; 4], Vec<&str>)> = vec![]; // (page block par line, box, words)
        for row in rows {
            let f: Vec<&str> = row.splitn(12, '\t').collect();
            if f.len() != 12 {
                continue;
            }
            let n = |i: usize| f[i].parse::<i32>().ok();
            let Some(level) = n(0) else { continue };
            let (Some(a), Some(b), Some(c), Some(d)) = (n(1), n(2), n(3), n(4)) else {
                continue;
            };
            let key = [a, b, c, d];
            match level {
                4 => {
                    if let (Some(l), Some(t), Some(w), Some(h)) = (n(6), n(7), n(8), n(9)) {
                        lines.push((
                            key,
                            [l, t, l.saturating_add(w), t.saturating_add(h)],
                            vec![],
                        ));
                    }
                }
                5 => {
                    let word = f[11].trim();
                    let conf = f[10].parse::<f32>().unwrap_or(-1.0);
                    if conf >= min_conf
                        && !word.is_empty()
                        && let Some(l) = lines.iter_mut().rev().find(|l| l.0 == key)
                    {
                        l.2.push(word);
                    }
                }
                _ => {}
            }
        }
        Ok(lines
            .into_iter()
            .filter(|l| !l.2.is_empty())
            .map(|l| (l.2.join(" "), l.1))
            .collect())
    }

    /// First trusted executable `name` in `dirs`. Relative entries are skipped.
    fn find(dirs: impl IntoIterator<Item = PathBuf>, name: &str, uid: u32) -> Option<PathBuf> {
        dirs.into_iter()
            .filter(|d| d.is_absolute())
            .find_map(|d| trusted(&d.join(name), uid))
    }

    /// The canonical path if it is a regular executable file that nobody else can replace: file, its folder and the
    /// folder it was found in (before following symlinks) not group- or world-writable, owned by root or by us.
    fn trusted(p: &Path, uid: u32) -> Option<PathBuf> {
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
    fn search_dirs(path: Option<&OsStr>) -> Vec<PathBuf> {
        let fixed = ["/usr/bin", "/usr/local/bin"].map(PathBuf::from);
        fixed
            .into_iter()
            .chain(path.into_iter().flat_map(std::env::split_paths))
            .collect()
    }

    fn my_uid() -> Option<u32> {
        Some(std::fs::metadata("/proc/self").ok()?.uid())
    }

    /// Resolved once per process: a trusted tesseract that lists `eng`.
    fn tesseract() -> Result<&'static Path, String> {
        static EXE: OnceLock<Result<PathBuf, String>> = OnceLock::new();
        EXE.get_or_init(|| {
            let exe = find(
                search_dirs(std::env::var_os("PATH").as_deref()),
                "tesseract",
                my_uid().ok_or(INSTALL)?,
            )
            .ok_or(INSTALL)?;
            let mut cmd = Command::new(&exe);
            cmd.arg("--list-langs");
            let out = capture(cmd, PROBE_MAX, PROBE_TIMEOUT).ok_or(INSTALL)?;
            String::from_utf8_lossy(&out)
                .lines()
                .any(|l| l == "eng")
                .then_some(exe)
                .ok_or_else(|| INSTALL.into())
        })
        .as_deref()
        .map_err(Clone::clone)
    }

    /// Stdout (at most `cap` bytes) of a short helper run with a clean environment, or None if it could not start or
    /// did not exit within `timeout` (then it is killed and reaped).
    fn capture(mut cmd: Command, cap: usize, timeout: Duration) -> Option<Vec<u8>> {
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

    /// Kills and reaps the child on every exit path, panics included (no zombies).
    struct Reap<'a>(&'a Job);

    impl Drop for Reap<'_> {
        fn drop(&mut self) {
            if let Some(mut c) = self.0.slot().take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }

    /// Runs tesseract on `rgb` and returns its TSV. Stops early on cancel or timeout.
    fn run_with(rgb: &RgbImage, job: &Job, timeout: Duration) -> Result<String, String> {
        let exe = tesseract()?;
        let (w, h) = rgb.dimensions();
        if w == 0 || h == 0 {
            return Err("Text detection failed (image)".into());
        }
        // Always start with a valid header: any other stdin makes tesseract read it as a list of file names.
        let head = format!("P6\n{w} {h}\n255\n");
        debug_assert_eq!(rgb.as_raw().len(), w as usize * h as usize * 3);
        // The slot lock is held from the cancel check to the store: `cancel()` sets its flag and then locks the slot,
        // so it either stops us before the spawn or finds and kills the stored child.
        let mut slot = job.slot();
        if job.is_cancelled() {
            return Err(CANCELLED.into());
        }
        // cwd `/` and the explicit `-c` (not the `tsv` config name) are both deliberate: tesseract falls back to a
        // config file named `tsv` in the working directory.
        let mut child = Command::new(exe)
            .args([
                "stdin",
                "stdout",
                "--psm",
                "3",
                "-l",
                "eng",
                "-c",
                "tessedit_create_tsv=1",
            ])
            .env_clear()
            .env("OMP_THREAD_LIMIT", "1")
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "Text detection failed (start)".to_string())?;
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Text detection failed (pipes)".into());
        };
        *slot = Some(child);
        drop(slot);
        let _reap = Reap(job);
        let (status, tsv) = std::thread::scope(|s| {
            // A write error (EPIPE after a kill, or a tesseract that quit early) is normal.
            let writer = s.spawn(move || {
                let _ = stdin
                    .write_all(head.as_bytes())
                    .and_then(|()| stdin.write_all(rgb.as_raw()));
            });
            let reader = s.spawn(move || {
                let mut buf = Vec::new();
                let _ = stdout.take(MAX_OUT as u64 + 1).read_to_end(&mut buf);
                buf
            });
            let start = Instant::now();
            let status = loop {
                let mut slot = job.slot();
                let Some(c) = slot.as_mut() else {
                    break Err(CANCELLED.to_string());
                };
                match c.try_wait() {
                    Ok(Some(st)) => break Ok(st),
                    Ok(None) if job.is_cancelled() => break kill(c, CANCELLED),
                    Ok(None) if start.elapsed() > timeout => {
                        break kill(c, "Text detection took too long");
                    }
                    Ok(None) => {}
                    Err(_) => break kill(c, "Text detection failed (wait)"),
                }
                drop(slot);
                std::thread::sleep(Duration::from_millis(20));
            };
            // Joined only now: the child has exited or been killed and reaped, so both pipes are closed.
            let _ = writer.join();
            (status, reader.join().unwrap_or_default())
        });
        let status = status?;
        if job.is_cancelled() {
            return Err(CANCELLED.into());
        }
        if tsv.len() > MAX_OUT {
            return Err("Text detection output too large".into());
        }
        if !status.success() {
            return Err(match status.code() {
                Some(n) => format!("Text detection failed (tesseract exit {n})"),
                None => "Text detection failed (tesseract exit signal)".into(),
            });
        }
        Ok(String::from_utf8_lossy(&tsv).into_owned())
    }

    fn kill(c: &mut Child, msg: &str) -> Result<std::process::ExitStatus, String> {
        let _ = c.kill();
        let _ = c.wait();
        Err(msg.to_string())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        fn fixture() -> RgbaImage {
            image::open(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/ocr-fox.png"
            ))
            .unwrap()
            .to_rgba8()
        }

        fn tiled(w: u32, h: u32) -> RgbaImage {
            let f = fixture();
            RgbaImage::from_fn(w, h, |x, y| *f.get_pixel(x % f.width(), y % f.height()))
        }

        /// The tesseract tests run only where tesseract and `eng` are installed; elsewhere they say so and pass.
        fn have_tesseract() -> bool {
            let ok = tesseract().is_ok();
            if !ok {
                eprintln!("skipped: no tesseract");
            }
            ok
        }

        fn tsv(rows: &[&str]) -> String {
            let mut s = format!("{HEADER}\n");
            for r in rows {
                s += r;
                s.push('\n');
            }
            s
        }

        #[test]
        fn to_base_maps_rects() {
            let m = |r: Option<PxRect>| r.map(|r| (r.x, r.y, r.w, r.h));
            assert_eq!(
                m(to_base([4, 6, 20, 30], 1, 100, 100, [10, 20])),
                Some((14, 26, 16, 24))
            );
            // scale 2: floor left/top, ceil right/bottom
            assert_eq!(
                m(to_base([5, 7, 21, 31], 2, 100, 100, [0, 0])),
                Some((2, 3, 9, 13))
            );
            // clamped to the image
            assert_eq!(
                m(to_base([-5, -5, 500, 500], 1, 100, 50, [0, 0])),
                Some((0, 0, 100, 50))
            );
            // empty after clamping
            assert!(to_base([200, 0, 300, 10], 1, 100, 100, [0, 0]).is_none());
            assert!(to_base([5, 5, 5, 9], 1, 100, 100, [0, 0]).is_none());
            // no overflow panic on absurd values
            assert!(to_base([0, 0, i32::MAX, i32::MAX], 2, 100, 100, [0, 0]).is_some());
        }

        #[test]
        fn keep_needs_an_alphanumeric() {
            assert!(keep("5") && keep("A"));
            assert!(!keep("-") && !keep("  ") && !keep(""));
        }

        #[test]
        fn on_white_composites_alpha() {
            let mut img = RgbaImage::new(3, 1);
            img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
            img.put_pixel(1, 0, image::Rgba([0, 0, 0, 0]));
            img.put_pixel(2, 0, image::Rgba([0, 0, 0, 128]));
            let rgb = on_white(&img);
            assert_eq!(rgb.as_raw()[..6], [255, 0, 0, 255, 255, 255]);
            assert!((126..=128).contains(&rgb.as_raw()[6])); // black at half alpha over white
        }

        #[test]
        fn invert_if_dark_rules() {
            let mut dark = RgbImage::from_pixel(4, 4, image::Rgb([20, 30, 40]));
            invert_if_dark(&mut dark);
            assert_eq!(dark.get_pixel(0, 0).0, [235, 225, 215]);
            let mut light = RgbImage::from_pixel(4, 4, image::Rgb([200, 210, 220]));
            invert_if_dark(&mut light);
            assert_eq!(light.get_pixel(0, 0).0, [200, 210, 220]);
        }

        #[test]
        fn dark_theme_reads_like_light() {
            if !have_tesseract() {
                return;
            }
            let mut img = fixture();
            for p in img.pixels_mut() {
                p.0 = [
                    30 + (255 - p.0[0]) / 2,
                    30 + (255 - p.0[1]) / 2,
                    30 + (255 - p.0[2]) / 2,
                    255,
                ];
            }
            let Ok(lines) = recognize(&img, [0, 0], &Job::default()) else {
                panic!("recognize failed")
            };
            let has = |w: &str| lines.iter().any(|l| l.text.contains(w));
            assert!(
                has("quick") && has("12345") && has("jugs"),
                "dark theme words missing"
            );
        }

        #[test]
        fn parse_tsv_rules() {
            let t = tsv(&[
                "1\t1\t0\t0\t0\t0\t0\t0\t100\t50\t-1\t",
                "4\t1\t1\t1\t1\t0\t10\t20\t80\t12\t-1\t",
                "5\t1\t1\t1\t1\t1\t10\t20\t30\t12\t95.5\tHello",
                "5\t1\t1\t1\t1\t2\t45\t20\t40\t12\t40.0\tnoise", // low conf
                "5\t1\t1\t1\t1\t3\t90\t20\t40\t12\t88\tworld",
                "4\t1\t1\t1\t2\t0\t10\t40\t50\t12\t-1\t",
                "5\t1\t1\t1\t2\t1\t10\t40\t50\t12\t30\tjunk", // line with only a low word: dropped
                "4\t1\t2\t1\t1\t0\t5\t60\t20\t10\t-1\t",
                "5\t1\t2\t1\t1\t1\t5\t60\t20\t10\t77\tcaf\u{e9}\u{4e2d}\u{6587}",
                "5\t1\t1\t1\t1\t4",                         // malformed: 6 fields
                "5\t1\t1\t1\t1\t4\t1\t1\t1\t1\t90",         // malformed: 11 fields
                "5\t9\t9\t9\t9\t1\t0\t0\t5\t5\t99\torphan", // no level-4 row for this key
                "5\t1\t2\t1\t1\t2\t0\t0\t5\t5\tabc\tbadconf",
            ]);
            let got = parse_tsv(&t, MIN_CONF).unwrap();
            assert_eq!(got.len(), 2);
            assert_eq!(got[0], ("Hello world".to_string(), [10, 20, 90, 32]));
            assert_eq!(
                got[1],
                ("caf\u{e9}\u{4e2d}\u{6587}".to_string(), [5, 60, 25, 70])
            );
            assert_eq!(parse_tsv(&t, 0.0).unwrap().len(), 3);
            assert!(parse_tsv("level\tpage_num\n", MIN_CONF).is_err());
            assert!(parse_tsv("", MIN_CONF).is_err());
            assert!(parse_tsv(&tsv(&[]), MIN_CONF).unwrap().is_empty());
        }

        #[test]
        fn find_rules() {
            let uid = my_uid().unwrap();
            let base = std::env::temp_dir().join(format!("snip-ocr-find-{}", std::process::id()));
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

        #[test]
        fn tiny_image_is_empty() {
            // Below MIN_SIDE: no process is started.
            let r = recognize(&RgbaImage::new(8, 8), [0, 0], &Job::default());
            assert!(r.is_ok_and(|l| l.is_empty()));
        }

        #[test]
        fn recognize_fixture() {
            if !have_tesseract() {
                return;
            }
            let img = fixture();
            let Ok(lines) = recognize(&img, [0, 0], &Job::default()) else {
                panic!("recognize failed")
            };
            assert!(lines.len() >= 2, "expected at least 2 lines");
            let find = |s: &str| lines.iter().position(|l| l.text.contains(s));
            let (Some(q), Some(j)) = (find("quick"), find("jugs")) else {
                panic!("expected words missing")
            };
            assert!(
                lines[q].text.contains("12345"),
                "12345 not on the quick line"
            );
            assert!(
                q < j && lines[q].rect.y < lines[j].rect.y,
                "lines out of order"
            );
            let (w, h) = img.dimensions();
            assert!(
                lines
                    .iter()
                    .all(|l| l.rect.x + l.rect.w <= w && l.rect.y + l.rect.h <= h),
                "rect outside image"
            );
        }

        #[test]
        fn origin_offsets_rects() {
            if !have_tesseract() {
                return;
            }
            let img = fixture();
            let (Ok(a), Ok(b)) = (
                recognize(&img, [0, 0], &Job::default()),
                recognize(&img, [7, 9], &Job::default()),
            ) else {
                panic!("recognize failed")
            };
            assert!(
                a.len() == b.len()
                    && a.iter()
                        .zip(&b)
                        .all(|(p, q)| (p.rect.x + 7, p.rect.y + 9) == (q.rect.x, q.rect.y))
            );
        }

        #[test]
        fn blank_image_has_no_lines() {
            if !have_tesseract() {
                return;
            }
            let white = RgbaImage::from_pixel(200, 100, image::Rgba([255, 255, 255, 255]));
            assert!(
                recognize(&white, [0, 0], &Job::default()).is_ok_and(|l| l.is_empty()),
                "blank must have no lines"
            );
        }

        #[test]
        fn cancel_before_start_runs_nothing() {
            let job = Job::default();
            job.cancel();
            let t = Instant::now();
            let r = recognize(&fixture(), [0, 0], &job);
            assert!(r.err().as_deref() == Some(CANCELLED), "must be cancelled");
            assert!(t.elapsed() < Duration::from_secs(1));
        }

        #[test]
        fn cancel_from_another_thread_kills_within_500ms() {
            if !have_tesseract() {
                return;
            }
            let (job, big) = (Job::default(), tiled(1920, 1080));
            let cancelled_at = std::thread::scope(|s| {
                let h = s.spawn(|| {
                    std::thread::sleep(Duration::from_millis(300));
                    let t = Instant::now();
                    job.cancel();
                    t
                });
                let r = recognize(&big, [0, 0], &job);
                let done = Instant::now();
                assert!(
                    r.err().as_deref() == Some(CANCELLED),
                    "expected the cancelled error"
                );
                done.duration_since(h.join().unwrap())
            });
            assert!(
                cancelled_at < Duration::from_millis(500),
                "cancel took too long"
            );
            assert!(job.slot().is_none(), "child not reaped");
        }

        #[test]
        fn timeout_kills_and_says_so() {
            if !have_tesseract() {
                return;
            }
            let job = Job::default();
            let rgb = on_white(&tiled(1920, 1080)); // built before the clock starts
            let t = Instant::now();
            let r = run_with(&rgb, &job, Duration::from_millis(50));
            assert!(r.err().as_deref() == Some("Text detection took too long"));
            assert!(t.elapsed() < Duration::from_secs(1), "timeout not enforced");
            assert!(job.slot().is_none(), "child not reaped");
        }

        /// Timing and accuracy, counts only: cargo test --release ocr_timing -- --ignored --nocapture
        #[test]
        #[ignore]
        fn ocr_timing() {
            const WORDS: [&str; 12] = [
                "The", "quick", "brown", "fox", "12345", "Pack", "my", "box", "with", "five",
                "dozen", "jugs",
            ];
            if !have_tesseract() {
                return;
            }
            for (w, h) in [(300, 62), (600, 300), (1920, 1080)] {
                let img = tiled(w, h);
                let t = Instant::now();
                let r = recognize(&img, [0, 0], &Job::default());
                let ms = t.elapsed().as_millis();
                let Ok(lines) = r else {
                    panic!("recognize failed")
                };
                // Words under MIN_CONF that are still correct (a gap in Copy all if dropped), counted on a second run.
                let rgb = on_white(&img);
                let all =
                    parse_tsv(&run_with(&rgb, &Job::default(), TIMEOUT).unwrap(), 0.0).unwrap();
                let low = parse_tsv(&run_with(&rgb, &Job::default(), TIMEOUT).unwrap(), MIN_CONF)
                    .unwrap();
                let words = |v: &[(String, [i32; 4])]| {
                    v.iter()
                        .flat_map(|l| l.0.split(' '))
                        .filter(|w| WORDS.contains(w))
                        .count()
                };
                eprintln!(
                    "ocr_timing: {w}x{h}: {} lines kept, {ms} ms, correct words conf>=60: {}, correct words conf<60 dropped: {}",
                    lines.len(),
                    words(&low),
                    words(&all) - words(&low)
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn too_big_limit() {
        assert!(!too_big(3840, 2160));
        assert!(too_big(3840, 2161));
        assert!(recognize(&RgbaImage::new(3840, 2161), [0, 0], &Job::default()).is_err());
    }
}
